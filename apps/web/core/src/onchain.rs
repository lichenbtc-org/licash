//! Bitcoin in the web wallet, as the Android core's (apps/mobile/core,
//! `wallet.rs`) and the desktop host's records tell it: looking for
//! payments in blocks, the coins found, the code to be paid at, and moving a
//! coin into notes. Over [`Esplora`], which the wallet trusts for the
//! chain; sending on Bitcoin (payouts) is not here.
//!
//! What the scan has done is the wallet's own (`silent_scan`, recorded
//! whole for each batch of blocks before the next is looked in): an
//! interrupted scan resumes where it was. A wallet that never looked starts
//! at the tip, never at the first block ([`watch`]).

use std::collections::HashMap;

use bitcoin::{FeeRate, OutPoint, Txid};
use licash_wallet::{
    least_deposited, least_deposited_through, Blocks, Deposit, DepositState, Msat, ProviderKind,
    ProviderOffer, Transport, Wallet,
};

use licash_mobile::history::moved_activity;

use crate::{
    esplora::{Esplora, Wire},
    views::*,
};

/// The blocks looked in at a time: fewer than the Android app's 144, which
/// bounds how long a slice holds the wallet.
pub const SCAN_BATCH: u32 = 36;

/// The fee rate of a move to notes and of a refund, in sat/vB: no
/// estimates known, as on Android.
const DEPOSIT_RATE: u64 = 2;
const REFUND_RATE: u64 = 2;

/// Blocks past a deposit's timeout within which its payment is looked for,
/// and its refund handed the network again, every [`LOOK_EVERY`] blocks:
/// two weeks. Every [`LOOK_LATE`] after, and once each time the wallet
/// opens.
const REFUND_BLOCKS: u32 = 2_016;
const LOOK_EVERY: u32 = 6;
const LOOK_LATE: u32 = 144;

const fn onchain_msat(sat: u64) -> u64 {
    sat.saturating_mul(1_000)
}

/// Make sure the wallet looks for payments on Bitcoin, from a block it
/// chooses once: `birthday`, if the person gave one (no later than the tip),
/// else the tip. The block it starts from, if it did not look already: that
/// is recorded durably before any block is looked in.
///
/// Only a source found to serve the wallet's chain is believed (`checked`
/// says it was, else it is asked first, before anything is recorded): one of
/// another network writes no marker. A wallet that looked already is left as
/// it is. Absent state proves nothing: the wallet never starts at the first
/// block for want of a marker, however old it is, or restored from words that
/// were paid on Bitcoin elsewhere: the person asks for that ([`rescan`]).
pub async fn begin<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    birthday: Option<u32>,
    checked: bool,
) -> Result<Option<u32>, Failure> {
    if !checked {
        chain.serves().await.map_err(Failure::unavailable)?;
    }
    if wallet.silent_next()?.is_some() {
        return Ok(None);
    }
    let tip = chain.height().await.map_err(Failure::unavailable)?;
    let from = birthday.map_or(tip, |b| b.min(tip));
    wallet.watch_silent(None, from)?;
    Ok(Some(from))
}

/// A wallet restored from its words: every fallback address its copy may have
/// handed out is watched, as the Android app does on each restore, so that
/// coins paid there are found by a scan from a block named, and the next
/// address handed out is past those paid.
pub fn restored<W: Wire>(wallet: &Wallet<W>) -> Result<(), Failure> {
    Ok(wallet.watch_fallbacks()?)
}

/// Look in up to `max` of the next blocks for payments and spends of the
/// coins found, as the hubs' tweaks and `chain` tell. Never before
/// [`watch`]: the wallet says it is not watching.
pub async fn scan<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    birthday: Option<u32>,
    max: u32,
) -> Result<Scan, Failure> {
    let (scanned, tweaks) = wallet.scan_silent_trusted(chain, max, None).await?;
    wallet.saw_tip(scanned.height);
    Ok(Scan {
        from: birthday.unwrap_or(0),
        next: scanned.next,
        height: scanned.height,
        tweaks,
        found: scanned.found.len() as u32,
        found_value: scanned.found.iter().map(|c| c.value).sum(),
    })
}

/// At the person's explicit word only: look for payments again from `from`,
/// else the first block it looked from, forgetting only what the chain told
/// (coins found, spends seen) until found again. The block it looks from
/// now, or none if the wallet never looked. Never later than it stands.
pub fn rescan<W: Wire>(
    wallet: &Wallet<W>,
    birthday: Option<u32>,
    from: Option<u32>,
) -> Result<Option<u32>, Failure> {
    let Some(next) = wallet.silent_next()? else {
        return Ok(None);
    };
    let from = from.or(birthday).unwrap_or(next).min(next);
    // As asked, every address the words make: a copy's fallbacks too.
    wallet.watch_fallbacks()?;
    wallet.watch_silent(None, from)?;
    Ok(Some(from))
}

/// The code to be paid at on Bitcoin, `amount` sat if given: an address any
/// wallet pays, handed out and watched from then on, and the wallet's
/// silent payment address while a hub's tweaks find payments to it. Refused
/// before the wallet looks for payments: an address handed out then could
/// be paid before the first block looked in.
pub fn bitcoin_code<W: Wire>(wallet: &Wallet<W>, amount: Option<u64>) -> Result<Code, Failure> {
    if wallet.silent_next()?.is_none() {
        return Err(Failure::unavailable(
            "Bitcoin is not reached yet: try again in a moment",
        ));
    }
    let tweaks = wallet.hubs()?.iter().any(|(_, info)| info.tweaks.is_some());
    let mut code = wallet.onchain_code(tweaks)?;
    code.amount = amount
        .filter(|a| *a != 0)
        .map(|a| Msat::from_sat(a).ok_or_else(|| Failure::invalid("too much")))
        .transpose()?;
    Ok(code.into())
}

/// Payments on their way to the fallback addresses handed out and not paid
/// yet (normally the one shown in Receive), as the chain source's mempool
/// lists them: in no block the wallet looked in yet. Shown, never spent:
/// only a scan finds coins. The addresses watched past those handed out are
/// not asked after, each a request every round: a payment to one is found
/// once in a block, as the scan watches them all.
pub async fn incoming<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
) -> Result<Vec<Activity>, Failure> {
    let mut txs = Vec::new();
    for script in wallet.unpaid_fallback_scripts()? {
        txs.extend(
            chain
                .unconfirmed(&script)
                .await
                .map_err(Failure::unavailable)?,
        );
    }
    Ok(wallet
        .unconfirmed_payments(&txs)?
        .into_iter()
        .map(|(outpoint, value)| Activity {
            id: outpoint.to_string(),
            kind: Kind::Onchain,
            state: State::Pending,
            amount_msat: onchain_msat(value),
            fee_msat: 0,
            detail: "waiting for a block".into(),
            at: None,
            memo: None,
            from: None,
            code: None,
        })
        .collect())
}

/// Once caught up: the payments of moves through providers found for
/// resuming to tell them of, the wallet's spends not in a block yet
/// broadcast again, and the coins of deposits whose notes never came taken
/// back. Each failure is logged by its step, none stops the others.
pub async fn caught_up<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    tip: u32,
    looked: &mut HashMap<String, u32>,
) {
    let _ = wallet.find_deposit_payments(chain).await;
    if let Ok(spends) = wallet.silent_spends() {
        for tx in spends {
            let _ = chain.broadcast(&tx).await;
        }
    }
    refund_deposits(wallet, chain, tip, looked).await;
}

/// Whether to act at `tip` on the deposit of `hash` timing out at
/// `timeout`: look for its payment, or hand its refund to the network again.
/// The first time since the wallet opened, then every [`LOOK_EVERY`] blocks,
/// every [`LOOK_LATE`] once [`REFUND_BLOCKS`] past its timeout.
fn refund_turn(looked: &mut HashMap<String, u32>, hash: &str, timeout: u32, tip: u32) -> bool {
    let late = tip > timeout.saturating_add(REFUND_BLOCKS);
    let every = if late { LOOK_LATE } else { LOOK_EVERY };
    if looked
        .get(hash)
        .is_some_and(|at| tip < at.saturating_add(every))
    {
        return false;
    }
    looked.insert(hash.to_owned(), tip);
    true
}

/// Take back the coins of each deposit past its timeout whose notes never
/// came, paid as far as the wallet knows, to its fallback address; and
/// hand the network again the refunds made, until found in a block. Never a
/// deposit whose notes were received, nor one whose lock it may have claimed.
async fn refund_deposits<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    tip: u32,
    looked: &mut HashMap<String, u32>,
) {
    let Ok(due) = wallet.deposits_to_refund(tip) else {
        return;
    };
    for deposit in due {
        let Some(terms) = &deposit.terms else {
            continue;
        };
        let timeout = deposit.refund_height().unwrap_or(terms.timeout);
        if !refund_turn(looked, &deposit.hash, timeout, tip) {
            continue;
        }
        let Some(funding) = deposit_paid(wallet, chain, &deposit).await else {
            continue;
        };
        let Ok(to) = wallet.fallback_address() else {
            return;
        };
        let rate = FeeRate::from_sat_per_vb(REFUND_RATE).expect("a rate");
        let value = bitcoin::Amount::from_sat(terms.pays);
        if let Ok(tx) =
            wallet.refund_deposit(&deposit.hash, funding, value, to.script_pubkey(), rate)
        {
            let _ = chain.broadcast(&tx).await;
        }
    }
    let Ok(deposits) = wallet.deposits() else {
        return;
    };
    for deposit in deposits {
        let (DepositState::Refunded(txid), Some(terms)) = (&deposit.state, &deposit.terms) else {
            continue;
        };
        let timeout = deposit.refund_height().unwrap_or(terms.timeout);
        if refund_found(wallet, *txid) || !refund_turn(looked, &deposit.hash, timeout, tip) {
            continue;
        }
        if let Ok(Some(tx)) = wallet.deposit_refund(&deposit.hash) {
            let _ = chain.broadcast(&tx).await;
        }
    }
}

/// Where the payment of `deposit` is, as far as the wallet knows: a
/// transaction of the wallet's in a block paying it, else the payment its
/// hub saw, found paying it in the block at the height it names: a refund
/// of one that pays it not could never confirm.
async fn deposit_paid<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    deposit: &Deposit,
) -> Option<OutPoint> {
    let terms = deposit.terms.as_ref()?;
    let address: bitcoin::Address<bitcoin::address::NetworkUnchecked> =
        terms.address.parse().ok()?;
    let script = address.assume_checked().script_pubkey();
    let spends = wallet.silent_spends_paying(&script).unwrap_or_default();
    for spend in spends.iter().filter(|s| s.height.is_some()) {
        let txid = spend.tx.compute_txid();
        let outputs = spend.tx.output.iter().enumerate();
        let mut paying =
            outputs.filter(|(_, o)| o.script_pubkey == script && o.value.to_sat() == terms.pays);
        if let Some((vout, _)) = paying.next() {
            return Some(OutPoint::new(txid, vout as u32));
        }
    }
    let (funding, height) = deposit.funding?;
    let hash = chain.hash(height).await.ok()?;
    let block = chain.block(&hash).await.ok()?;
    let tx = block
        .txdata
        .iter()
        .find(|tx| tx.compute_txid() == funding.txid);
    let output = tx.and_then(|tx| tx.output.get(funding.vout as usize));
    output
        .is_some_and(|o| o.script_pubkey == script && o.value.to_sat() == terms.pays)
        .then_some(funding)
}

/// Whether the refund `txid` made of a deposit was found in a block: its coin
/// the wallet's, spent since or not.
pub fn refund_found<T: Transport>(wallet: &Wallet<T>, txid: Txid) -> bool {
    let coin = OutPoint::new(txid, 0);
    matches!(wallet.silent_coin_output(&coin), Ok(Some(_)))
        || matches!(wallet.silent_spent_at(&coin), Ok(Some(_)))
}

/// Whether `deposit` was paid in a block, as its hub saw, by a transaction
/// spending no coin of the wallet's still shown (`reserved`, as moving):
/// another's, or the wallet's own once a scan saw it.
fn seen_paid(deposit: &Deposit, reserved: &[(Txid, u64)]) -> bool {
    let shown = |paid: &OutPoint| reserved.iter().any(|(by, _)| *by == paid.txid);
    deposit.funding.is_some_and(|(paid, _)| !shown(&paid))
}

/// What moves to notes hold once their payment is in a block and before
/// their notes are received: no longer the wallet's coins, not yet its
/// notes.
fn confirmed_moves<W: Wire>(wallet: &Wallet<W>, reserved: &[(Txid, u64)]) -> Result<u64, Failure> {
    let mut receipts = None;
    let mut moving = 0;
    for deposit in wallet.deposits()? {
        let Some(terms) = deposit.terms.as_ref() else {
            continue;
        };
        if deposit.state != DepositState::Open {
            continue;
        }
        if let Some(lock) = &deposit.lock {
            let receipts = match &receipts {
                Some(receipts) => receipts,
                None => receipts.insert(wallet.receipts()?),
            };
            if receipts.iter().any(|r| &r.id == lock) {
                continue;
            }
        }
        let Ok(address) = terms
            .address
            .parse::<bitcoin::Address<bitcoin::address::NetworkUnchecked>>()
        else {
            continue;
        };
        let script = address.assume_checked().script_pubkey();
        let spends = wallet.silent_spends_paying(&script)?;
        if seen_paid(&deposit, reserved) || spends.iter().any(|s| s.height.is_some()) {
            moving += deposit.amount;
        }
    }
    Ok(moving)
}

/// The coins on Bitcoin, in sat: `onchain` is what the wallet holds free,
/// `moving` what moves to notes and has left it. Of the latter, the coins
/// that pending transactions spend, by those transactions' ids, with their
/// values.
pub fn count_coins<W: Wire>(
    wallet: &Wallet<W>,
    balance: &mut Balance,
) -> Result<Vec<(Txid, u64)>, Failure> {
    let mut reserved = Vec::new();
    let sent = licash_mobile::sending::sent_txids(wallet.path());
    for coin in wallet.silent_coins()? {
        match coin.spending {
            // Sent to an address: gone from the wallet, not moving to notes.
            Some(by) if sent.contains(&by) => {}
            Some(by) => {
                balance.moving += coin.value;
                reserved.push((by, coin.value));
            }
            None => balance.onchain += coin.value,
        }
    }
    balance.moving += confirmed_moves(wallet, &reserved)?;
    Ok(reserved)
}

/// The coins on Bitcoin ([`count_coins`]) and what contracts hold and
/// protect, as the Android core counts them, the chain being at `tip`:
/// `onchain`, `moving`, `covered_msat`, `opening` and `reserved`. A build
/// without vaults has no contracts.
pub fn count_held<W: Wire>(
    wallet: &Wallet<W>,
    tip: u32,
    balance: &mut Balance,
) -> Result<(), Failure> {
    let reserved = count_coins(wallet, balance)?;
    #[cfg(feature = "vaults")]
    licash_mobile::contracts::contracted_balance(wallet, tip, balance, &reserved)?;
    #[cfg(not(feature = "vaults"))]
    let _ = (tip, reserved);
    Ok(())
}

/// The coins vaults being opened will deposit, not reserved in the wallet for
/// their funding yet: no move is to take them (the Android core's
/// `opening_coins`). The opening only names its coin in the vault store;
/// the wallet marks it spent once the funding is signed. Those older than an
/// opening may take ([`holder::OPENS_WITHIN`], `now` in seconds), or given
/// up, keep none. A build without vaults has none.
#[cfg(feature = "vaults")]
pub fn opening_coins<T: Transport>(wallet: &Wallet<T>, now: i64) -> Result<Vec<OutPoint>, Failure> {
    use licash_contracts::holder::{self, Phase};
    let all = holder::list(wallet.path()).map_err(|e| Failure::failed(format!("{e:#}")))?;
    Ok(all
        .iter()
        .filter(|c| {
            c.abandoned.is_none()
                && c.phase < Phase::Funded
                && now - c.created_at < holder::OPENS_WITHIN
        })
        .map(|c| c.deposit)
        .collect())
}

#[cfg(not(feature = "vaults"))]
pub fn opening_coins<T: Transport>(_: &Wallet<T>, _: i64) -> Result<Vec<OutPoint>, Failure> {
    Ok(Vec::new())
}

/// What each of `providers` takes for a deposit at each of `hubs`, with
/// the hub and the provider, those that take none left out.
async fn deposit_offers<W: Wire>(
    wallet: &Wallet<W>,
    providers: &[String],
    hubs: &[(String, licash_api::Info)],
) -> Vec<(String, String, licash_wallet::DepositOffer)> {
    let mut offers = Vec::new();
    for (hub, _) in hubs {
        for provider in providers {
            if let Ok(offer) = wallet.deposit_offer(provider, hub).await {
                offers.push((hub.clone(), provider.clone(), offer));
            }
        }
    }
    offers
}

/// What moving the coin `coin` (`txid:vout`) whole to notes costs, as
/// [`move_to_licash`] of the same arguments would: the sat that do not
/// come to the notes, those paying the Bitcoin transaction among them.
/// Nothing is asked of a provider to be kept, nor paid.
pub async fn move_fee<W: Wire>(
    wallet: &Wallet<W>,
    providers: &[String],
    now: i64,
    coin: &str,
    hub: Option<&str>,
) -> Result<u64, Failure> {
    let opening = opening_coins(wallet, now)?;
    let coin = licash_mobile::sending::free_coin(wallet, &opening, coin)?;
    let rate = FeeRate::from_sat_per_vb(DEPOSIT_RATE).expect("a rate");
    let mut hubs = wallet.hubs()?;
    if let Some(only) = hub {
        hubs.retain(|(url, _)| url == only);
    }
    let offers = deposit_offers(wallet, providers, &hubs).await;
    let mut ranked = Vec::new();
    for (hub, _) in &hubs {
        let at: Vec<_> = offers.iter().filter(|o| o.0 == *hub).cloned().collect();
        let offer = |(_, provider, offer): &(String, String, licash_wallet::DepositOffer)| {
            ProviderOffer::deposit(provider, offer, coin.value)
        };
        let value = Msat::from_sat(coin.value).unwrap_or(Msat::MAX);
        ranked.extend(wallet.rank_providers(ProviderKind::Deposit, hub, value, at, offer)?);
    }
    let notes = match ranked.first() {
        Some((hub, provider, _)) => {
            wallet
                .silent_deposit_quote(provider, hub, coin.outpoint, rate)
                .await?
        }
        None => {
            let direct = hubs.iter().find(|(_, info)| info.deposits.is_some());
            let (hub, _) = direct.ok_or_else(|| {
                Failure::invalid(
                    "no hub trusted takes coins on Bitcoin, nor a swap provider at one",
                )
            })?;
            wallet
                .silent_deposit_quote_at(hub, coin.outpoint, rate)
                .await?
        }
    };
    Ok(coin.value.saturating_sub(notes))
}

/// Move a coin paid on Bitcoin, whole and alone, to notes: through the swap
/// provider of `providers` that takes it for least, else at a hub trusted
/// that takes deposits itself, broadcast through `chain`: the move, under
/// way. The coin `coin` (`txid:vout`) the user named, even the one held back
/// for a forced close's fees; else the largest. Never a coin a vault being
/// opened will deposit ([`opening_coins`] at `now`, in seconds). A coin
/// named that is none of the wallet's free to move is refused as invalid, in
/// a sentence for the user. With a `hub` (its URL), at that hub alone: its
/// providers, else itself if it takes deposits, else refused as invalid.
pub async fn move_to_licash<W: Wire>(
    wallet: &Wallet<W>,
    chain: &Esplora<W>,
    providers: &[String],
    now: i64,
    coin: Option<&str>,
    hub: Option<&str>,
) -> Result<Activity, Failure> {
    let opening = opening_coins(wallet, now)?;
    let named = match coin {
        Some(coin) => Some(licash_mobile::sending::free_coin(wallet, &opening, coin)?),
        None => None,
    };
    let rate = FeeRate::from_sat_per_vb(DEPOSIT_RATE).expect("a rate");
    let mut hubs = wallet.hubs()?;
    if let Some(only) = hub {
        hubs.retain(|(url, _)| url == only);
    }
    let offers = deposit_offers(wallet, providers, &hubs).await;
    let direct = hubs
        .iter()
        .find_map(|(url, info)| Some((url.clone(), info.deposits?)));
    let least = match (offers.first(), &direct) {
        (Some((_, _, offer)), _) => least_deposited_through(&offer.terms, rate),
        (None, Some((_, offer))) => least_deposited(offer, rate),
        (None, None) => {
            return Err(Failure::invalid(match hub {
                Some(_) => "that hub takes no coins on Bitcoin, nor a swap provider at it",
                None => "no hub trusted takes coins on Bitcoin, nor a swap provider at one",
            }))
        }
    };
    // One coin, whole: coins are never joined, nor change left.
    let coin = match named {
        Some(coin) => coin,
        None => wallet
            .silent_coins()?
            .into_iter()
            .filter(|c| c.spending.is_none() && !opening.contains(&c.outpoint))
            .max_by_key(|c| c.value)
            .ok_or(Failure::Insufficient {
                needed_msat: onchain_msat(least),
                available_msat: 0,
            })?,
    };
    // Each hub's providers in the order the market ranks them for the coin.
    let mut ranked = Vec::new();
    for (hub, _) in &hubs {
        let at: Vec<_> = offers.iter().filter(|o| o.0 == *hub).cloned().collect();
        let offer = |(_, provider, offer): &(String, String, licash_wallet::DepositOffer)| {
            ProviderOffer::deposit(provider, offer, coin.value)
        };
        let value = Msat::from_sat(coin.value).unwrap_or(Msat::MAX);
        ranked.extend(wallet.rank_providers(ProviderKind::Deposit, hub, value, at, offer)?);
    }
    let offers = ranked;
    let mut moved = None;
    for (hub, provider, _) in &offers {
        match wallet
            .deposit_silent_through(provider, hub, coin.outpoint, rate)
            .await
        {
            Ok(paying) => {
                moved = Some(Ok(paying));
                break;
            }
            Err(e) => moved = Some(Err(e)),
        }
    }
    let (deposit, tx) = match (moved, direct) {
        (Some(Ok(paying)), _) => paying,
        // Why the last provider would not, not why a hub would not.
        (Some(Err(e)), _) => return Err(e.into()),
        (None, Some((hub, _))) => wallet.deposit_silent(&hub, coin.outpoint, rate).await?,
        (None, None) => unreachable!("a provider or a hub, else returned above"),
    };
    if let Err(e) = chain.broadcast(&tx).await {
        // Relay may have succeeded before the response failed. The wallet
        // keeps the signed transaction and its inputs; rounds broadcast it
        // again.
        return Err(Failure::unavailable(format!(
            "broadcast outcome unknown; transaction {} kept for retry: {e}",
            tx.compute_txid()
        )));
    }
    Ok(moved_activity(&deposit))
}

#[cfg(test)]
mod tests {
    use bitcoin::{hashes::Hash, ScriptBuf};
    use licash::spend::ChainProfile;

    use std::sync::Arc;

    use super::*;
    use crate::{
        esplora::tests::{esplora, paying, Chain, Fake},
        filters::Filters,
    };

    const SEED: [u8; 32] = [7; 32];

    fn wallet(fake: &Fake, dir: &tempfile::TempDir) -> Wallet<Fake> {
        let path = dir.path().join("wallet.sqlite");
        Wallet::create(
            &path,
            &SEED,
            ChainProfile::Core30DefaultRegtest,
            fake.clone(),
        )
        .unwrap()
    }

    fn pay_to(wallet: &Wallet<Fake>, fake: &Fake, value: u64) -> ScriptBuf {
        let script = wallet.fallback_address().unwrap().script_pubkey();
        let n = fake.chain.lock().unwrap().blocks.len() as u32;
        fake.chain
            .lock()
            .unwrap()
            .mine(vec![paying(&script, value, n)]);
        script
    }

    /// A block paying no one.
    fn fill(fake: &Fake) {
        let n = fake.chain.lock().unwrap().blocks.len() as u32;
        let tx = paying(&ScriptBuf::new(), 0, n);
        fake.chain.lock().unwrap().mine(vec![tx]);
    }

    fn asked_for_blocks(fake: &Fake) -> usize {
        let asked = fake.asked.lock().unwrap();
        asked.iter().filter(|p| p.starts_with("block/")).count()
    }

    #[test]
    fn a_vault_being_opened_keeps_its_coin_from_a_move_until_it_is_funded_given_up_or_late() {
        use licash_contracts::holder;
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&Fake::new(Chain::new(3)), &dir);
        // No vault, no coin kept back.
        assert!(opening_coins(&wallet, 1_000).unwrap().is_empty());
        holder::seed_contract(wallet.path(), "https://hub.test", &Default::default()).unwrap();
        let opening = holder::list(wallet.path()).unwrap();
        let (deposit, began) = (opening[0].deposit, opening[0].created_at);
        assert_eq!(opening[0].phase, licash_contracts::holder::Phase::Started);
        assert_eq!(opening_coins(&wallet, began + 10).unwrap(), [deposit]);
        // An opening older than it may take keeps none.
        let late = began + holder::OPENS_WITHIN;
        assert!(opening_coins(&wallet, late).unwrap().is_empty());
        // Funded, its deposit is spent in the wallet's own record: no reserve here.
        let file = rusqlite::Connection::open(wallet.path()).unwrap();
        file.execute("UPDATE contracts SET phase = 5", []).unwrap();
        assert!(opening_coins(&wallet, began + 10).unwrap().is_empty());
        // Given up, none.
        file.execute("UPDATE contracts SET phase = 0, abandoned = 'given up'", [])
            .unwrap();
        assert!(opening_coins(&wallet, began + 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_wallet_that_never_looked_scans_nothing_and_asks_for_no_block() {
        let fake = Fake::new(Chain::new(20));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        assert_eq!(wallet.silent_next().unwrap(), None);
        assert!(scan(&wallet, &chain, None, SCAN_BATCH).await.is_err());
        assert_eq!(wallet.silent_next().unwrap(), None);
        assert_eq!(asked_for_blocks(&fake), 0);
        // No address is handed out before it looks.
        let refused = bitcoin_code(&wallet, None).unwrap_err();
        assert!(refused.to_string().contains("not reached yet"));
    }

    #[tokio::test]
    async fn a_wallet_without_a_marker_starts_at_the_tip_when_asked_not_at_the_first_block() {
        // Existing web wallets and restored ones: no marker proves nothing.
        let fake = Fake::new(Chain::new(20));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        assert_eq!(begin(&wallet, &chain, None, false).await.unwrap(), Some(19));
        assert_eq!(wallet.silent_next().unwrap(), Some(19));
        // Once it looks, it is left as it is, whatever is asked.
        assert_eq!(begin(&wallet, &chain, Some(2), false).await.unwrap(), None);
        assert_eq!(wallet.silent_next().unwrap(), Some(19));
        let scanned = scan(&wallet, &chain, Some(19), SCAN_BATCH).await.unwrap();
        assert_eq!((scanned.next, scanned.height), (20, 19));
        assert_eq!(asked_for_blocks(&fake), 0);
    }

    #[tokio::test]
    async fn a_birthday_given_is_the_start_no_later_than_the_tip() {
        let fake = Fake::new(Chain::new(20));
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (wallet(&fake, &one), wallet(&fake, &two));
        let chain = esplora(&fake);
        assert_eq!(begin(&a, &chain, Some(3), false).await.unwrap(), Some(3));
        assert_eq!(begin(&b, &chain, Some(500), false).await.unwrap(), Some(19));
    }

    #[tokio::test]
    async fn a_source_serving_another_network_writes_no_marker() {
        let fake = Fake::new(Chain::new(20));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let other = Esplora::new(
            "https://esplora.test/api".into(),
            ChainProfile::Mutinynet,
            fake.clone(),
        );
        let refused = begin(&wallet, &other, None, false).await.unwrap_err();
        assert!(
            refused.to_string().contains("not the wallet's"),
            "{refused}"
        );
        assert_eq!(wallet.silent_next().unwrap(), None);
        // Nor with a birthday named.
        assert!(begin(&wallet, &other, Some(3), false).await.is_err());
        assert_eq!(wallet.silent_next().unwrap(), None);
        assert_eq!(asked_for_blocks(&fake), 0);
    }

    #[tokio::test]
    async fn a_source_already_found_to_serve_is_not_asked_again() {
        let fake = Fake::new(Chain::new(20));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        begin(&wallet, &chain, None, true).await.unwrap();
        let asked = fake.asked.lock().unwrap().clone();
        assert!(
            !asked.iter().any(|p| p.starts_with("block-height/")),
            "{asked:?}"
        );
    }

    #[tokio::test]
    async fn a_wallet_restored_finds_the_fallbacks_paid_and_hands_out_the_next() {
        let fake = Fake::new(Chain::new(10));
        let (one, two, three) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        // The wallet the words made first handed out its first fallback
        // address, and was paid there.
        let first = wallet(&fake, &one);
        let handed = first.fallback_address().unwrap();
        pay_to(&first, &fake, 30_000);
        let chain = esplora(&fake);

        // Restored, the same words, naming a block before the payment.
        let restored_wallet = wallet(&fake, &two);
        restored(&restored_wallet).unwrap();
        assert_eq!(
            begin(&restored_wallet, &chain, Some(5), false)
                .await
                .unwrap(),
            Some(5)
        );
        while scan(&restored_wallet, &chain, Some(5), 4)
            .await
            .unwrap()
            .next
            <= 10
        {}
        let coins = restored_wallet.silent_coins().unwrap();
        assert_eq!(coins.len(), 1, "the coin paid before the restore");
        assert_eq!(coins[0].value, 30_000);
        // Index 0 was used: the next code is past it.
        let code = bitcoin_code(&restored_wallet, None).unwrap();
        assert_ne!(code.address.as_deref(), Some(handed.to_string().as_str()));

        // Without it, no fallback address is watched and the coin stays hidden.
        let hidden = wallet(&fake, &three);
        begin(&hidden, &chain, Some(5), false).await.unwrap();
        while scan(&hidden, &chain, Some(5), 4).await.unwrap().next <= 10 {}
        assert!(hidden.silent_coins().unwrap().is_empty());
    }

    #[tokio::test]
    async fn payments_are_found_in_slices_and_an_interrupted_scan_resumes() {
        let fake = Fake::new(Chain::new(10));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        wallet.watch_silent(None, 5).unwrap();
        // Handed out after the marker: watched from then on.
        let code = bitcoin_code(&wallet, Some(3_000)).unwrap();
        assert!(code.address.is_some());
        for _ in 0..10 {
            fill(&fake);
        }
        let script = pay_to(&wallet, &fake, 50_000);
        for _ in 0..4 {
            fill(&fake);
        }
        // Block 20 pays the address; blocks 5..=24 are to look in.
        let tip = fake.chain.lock().unwrap().blocks.len() as u32 - 1;
        assert_eq!(tip, 24);
        let first = scan(&wallet, &chain, Some(5), 4).await.unwrap();
        assert_eq!((first.next, first.height, first.found), (9, 24, 0));
        assert_eq!(wallet.silent_next().unwrap(), Some(9));
        // A block cannot be fetched: nothing of the slice is half recorded.
        *fake.broken.lock().unwrap() = Some(12);
        let chain = esplora(&fake);
        assert!(scan(&wallet, &chain, Some(5), 4).await.is_err());
        assert_eq!(wallet.silent_next().unwrap(), Some(9));
        *fake.broken.lock().unwrap() = None;
        let chain = esplora(&fake);
        let mut found = 0;
        loop {
            let slice = scan(&wallet, &chain, Some(5), 4).await.unwrap();
            found += slice.found;
            if slice.next > slice.height {
                assert_eq!(slice.found_value, 0);
                break;
            }
        }
        assert_eq!(found, 1);
        let coins = wallet.silent_coins().unwrap();
        assert_eq!(coins.len(), 1);
        assert_eq!((coins[0].value, coins[0].height), (50_000, 20));
        assert!(wallet.fallback_scripts().unwrap().contains(&script));
        let mut balance = Balance::default();
        count_coins(&wallet, &mut balance).unwrap();
        assert_eq!((balance.onchain, balance.moving), (50_000, 0));
        let lines =
            crate::history::history(&wallet, &HashMap::from([(20, 1_700_000_000)])).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].amount_msat, 50_000_000);
        assert_eq!(lines[0].detail, "block 20");
        assert_eq!(lines[0].at, Some(1_700_000_000));
        assert!(matches!(lines[0].kind, Kind::Onchain));
        // A coin a contract's funding spent, which the wallet lists no more
        // once the spend is in a block, keeps its line: the journal has its
        // block (here, another output of the transaction of the coin found).
        let spent = bitcoin::OutPoint::new(coins[0].outpoint.txid, 7);
        let gone = licash_mobile::history::funding_coins(&wallet, &[(spent, 40_000)]).unwrap();
        assert_eq!(gone, vec![(spent, 40_000, 20)]);
        let unknown = bitcoin::OutPoint::new(bitcoin::Txid::from_byte_array([9; 32]), 0);
        let none = licash_mobile::history::funding_coins(&wallet, &[(unknown, 1)]);
        assert!(none.unwrap().is_empty());
        // Nothing is found twice.
        let again = scan(&wallet, &chain, Some(5), SCAN_BATCH).await.unwrap();
        assert_eq!(again.found, 0);
    }

    /// The page reads what the desktop host serializes: the records are the
    /// Android core's, so a line, its details and its notes are JSON as in
    /// `apps/ui/test/fixtures.ts` (written from the same records).
    #[tokio::test]
    async fn a_coins_line_details_and_notes_serialize_as_the_desktop_host_does() {
        use serde_json::json;

        use crate::history::{details, history, notes_of};

        let fake = Fake::new(Chain::new(10));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        wallet.watch_silent(None, 5).unwrap();
        bitcoin_code(&wallet, None).unwrap();
        assert!(history(&wallet, &HashMap::new()).unwrap().is_empty());
        for _ in 0..4 {
            fill(&fake);
        }
        pay_to(&wallet, &fake, 50_000);
        for _ in 0..4 {
            fill(&fake);
        }
        while scan(&wallet, &chain, Some(5), SCAN_BATCH)
            .await
            .unwrap()
            .next
            <= 18
        {}
        let lines = history(&wallet, &HashMap::from([(14, 1_700_000_000)])).unwrap();
        assert_eq!(lines.len(), 1);
        let id = lines[0].id.clone();
        assert_eq!(
            serde_json::to_value(&lines[0]).unwrap(),
            json!({
                "id": id, "kind": "onchain", "state": "done",
                "amount_msat": 50_000_000, "fee_msat": 0, "detail": "block 14",
                "at": 1_700_000_000, "memo": null, "from": null, "code": null,
            })
        );
        let shown = details(&wallet, Kind::Onchain, id.clone(), 18).unwrap();
        let value = serde_json::to_value(&shown).unwrap();
        assert_eq!(value["type"], "coin");
        assert_eq!(value["tx"]["height"], 14);
        assert_eq!(value["vout"], 0);
        assert_eq!(value["change"], false);
        assert_eq!(value["moving"], json!(null));
        let notes = notes_of(&wallet, Kind::Onchain, id).unwrap();
        assert_eq!(
            serde_json::to_value(&notes).unwrap(),
            json!({"spent": [], "made": [], "paid": []})
        );
        // What is no line of the history is told as the host does.
        let missing = details(&wallet, Kind::Sent, "none".into(), 0).unwrap_err();
        assert_eq!(missing.json()["kind"], "invalid");
        assert_eq!(missing.json()["message"], "nothing in the history is none");
    }

    #[tokio::test]
    async fn a_rescan_looks_back_only_when_asked_and_never_forward() {
        let fake = Fake::new(Chain::new(10));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        assert_eq!(rescan(&wallet, None, Some(2)).unwrap(), None);
        begin(&wallet, &chain, None, false).await.unwrap();
        assert_eq!(wallet.silent_next().unwrap(), Some(9));
        // The first block it looked from, no later than it stands.
        assert_eq!(rescan(&wallet, Some(7), None).unwrap(), Some(7));
        assert_eq!(wallet.silent_next().unwrap(), Some(7));
        assert_eq!(rescan(&wallet, Some(7), Some(100)).unwrap(), Some(7));
        assert_eq!(rescan(&wallet, None, Some(1)).unwrap(), Some(1));
        assert_eq!(wallet.silent_next().unwrap(), Some(1));
    }

    #[tokio::test]
    async fn payments_on_their_way_are_hints_that_no_scan_found() {
        let fake = Fake::new(Chain::new(6));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        wallet.watch_silent(None, 5).unwrap();
        bitcoin_code(&wallet, None).unwrap();
        assert!(incoming(&wallet, &chain).await.unwrap().is_empty());
        let script = wallet.fallback_address().unwrap().script_pubkey();
        let tx = paying(&script, 7_000, 99);
        let other = paying(&ScriptBuf::new(), 1, 98);
        fake.mempool.lock().unwrap().extend([tx.clone(), other]);
        let waiting = incoming(&wallet, &chain).await.unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].amount_msat, 7_000_000);
        assert!(matches!(waiting[0].state, State::Pending));
        assert_eq!(waiting[0].id, format!("{}:0", tx.compute_txid()));
        // Once a block has it and a scan finds it, it is a coin, not a hint.
        fake.chain.lock().unwrap().mine(vec![tx]);
        fake.mempool.lock().unwrap().clear();
        let chain = esplora(&fake);
        while scan(&wallet, &chain, None, 4).await.unwrap().next <= 6 {}
        assert_eq!(wallet.silent_coins().unwrap().len(), 1);
        fake.mempool
            .lock()
            .unwrap()
            .push(paying(&script, 7_000, 99));
        assert!(incoming(&wallet, &chain).await.unwrap().is_empty());
        let unrelated = Txid::from_byte_array([1; 32]);
        assert!(!refund_found(&wallet, unrelated));
    }

    /// How many mempool lists of an address the source was asked for, by
    /// the script of each.
    fn mempool_asks(fake: &Fake) -> Vec<String> {
        let asked = fake.asked.lock().unwrap();
        let mut asks: Vec<String> = asked
            .iter()
            .filter(|p| p.ends_with("/txs/mempool"))
            .cloned()
            .collect();
        asks.sort();
        asks
    }

    fn mempool_path(script: &ScriptBuf) -> String {
        let address = bitcoin::Address::from_script(script, bitcoin::Network::Regtest).unwrap();
        format!("address/{address}/txs/mempool")
    }

    #[tokio::test]
    async fn only_the_address_shown_and_not_paid_is_asked_after_and_the_next_once_it_is_paid() {
        let fake = Fake::new(Chain::new(6));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        let chain = esplora(&fake);
        wallet.watch_silent(None, 5).unwrap();
        // None handed out: nothing is asked.
        incoming(&wallet, &chain).await.unwrap();
        assert!(mempool_asks(&fake).is_empty());
        // One handed out: one request, though 21 addresses are watched.
        bitcoin_code(&wallet, None).unwrap();
        assert_eq!(wallet.fallback_scripts().unwrap().len(), 21);
        let first = wallet.fallback_address().unwrap().script_pubkey();
        incoming(&wallet, &chain).await.unwrap();
        assert_eq!(mempool_asks(&fake), [mempool_path(&first)]);
        // Paid in a block and found, it is no longer asked after: the next
        // handed out is.
        fake.chain
            .lock()
            .unwrap()
            .mine(vec![paying(&first, 5_000, 70)]);
        let chain = esplora(&fake);
        while scan(&wallet, &chain, None, 4).await.unwrap().next <= 6 {}
        assert_eq!(wallet.silent_coins().unwrap().len(), 1);
        fake.asked.lock().unwrap().clear();
        incoming(&wallet, &chain).await.unwrap();
        assert!(mempool_asks(&fake).is_empty());
        bitcoin_code(&wallet, None).unwrap();
        let second = wallet.fallback_address().unwrap().script_pubkey();
        assert_ne!(first, second);
        incoming(&wallet, &chain).await.unwrap();
        assert_eq!(mempool_asks(&fake), [mempool_path(&second)]);
    }

    #[tokio::test]
    async fn a_payment_to_an_address_not_asked_after_is_found_once_mined() {
        let fake = Fake::new(Chain::new(6));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        wallet.watch_silent(None, 5).unwrap();
        bitcoin_code(&wallet, None).unwrap();
        let shown = wallet.fallback_address().unwrap().script_pubkey();
        // An address of the gap, past the one shown: watched, never handed out.
        let scanner = wallet.silent_keys().scanner([]);
        let gap = {
            let found = scanner.fallback(7).unwrap();
            let key = bitcoin::key::TweakedPublicKey::dangerous_assume_tweaked(found.output);
            ScriptBuf::new_p2tr_tweaked(key)
        };
        assert!(wallet.fallback_scripts().unwrap().contains(&gap));
        assert!(!wallet.unpaid_fallback_scripts().unwrap().contains(&gap));
        // On its way it is not shown (nothing asks the source for it) ...
        let tx = paying(&gap, 9_000, 71);
        fake.mempool.lock().unwrap().push(tx.clone());
        let chain = esplora(&fake);
        assert!(incoming(&wallet, &chain).await.unwrap().is_empty());
        assert_eq!(mempool_asks(&fake), [mempool_path(&shown)]);
        // ... and once mined, the scan finds it as a coin.
        fake.mempool.lock().unwrap().clear();
        fake.chain.lock().unwrap().mine(vec![tx]);
        let chain = esplora(&fake);
        while scan(&wallet, &chain, None, 4).await.unwrap().next <= 6 {}
        let coins = wallet.silent_coins().unwrap();
        assert_eq!(coins.len(), 1);
        assert_eq!(coins[0].value, 9_000);
    }

    /// A wallet made of the tests' seed, watching from block 1, paying
    /// nobody: the script of the address it shows.
    fn watching_from_the_first(fake: &Fake, dir: &tempfile::TempDir) -> (Wallet<Fake>, ScriptBuf) {
        let wallet = wallet(fake, dir);
        wallet.watch_silent(None, 1).unwrap();
        bitcoin_code(&wallet, None).unwrap();
        let script = wallet.fallback_address().unwrap().script_pubkey();
        (wallet, script)
    }

    /// Look in every block there is, a slice at a time, a new source read each
    /// slice as the worker does: the requests asked, their bytes, and how many
    /// of them were for whole blocks.
    async fn catch_up(
        fake: &Fake,
        wallet: &Wallet<Fake>,
        filters: Option<&Arc<Filters>>,
    ) -> (usize, usize, usize) {
        fake.asked.lock().unwrap().clear();
        fake.bytes.store(0, std::sync::atomic::Ordering::SeqCst);
        loop {
            let chain = esplora(fake).with_filters(filters.cloned());
            let scanned = scan(wallet, &chain, None, SCAN_BATCH).await.unwrap();
            if scanned.next > scanned.height {
                break;
            }
        }
        let asked = fake.asked.lock().unwrap();
        let blocks = asked
            .iter()
            .filter(|p| p.starts_with("block/") && p.ends_with("/raw"))
            .count();
        let bytes = fake.bytes.load(std::sync::atomic::Ordering::SeqCst);
        (asked.len(), bytes, blocks)
    }

    fn block_server() -> Arc<Filters> {
        Arc::new(Filters::new(
            crate::esplora::tests::CDN.into(),
            ChainProfile::Core30DefaultRegtest,
        ))
    }

    /// A chain of 450 blocks, a payment in the 450th and 12 blocks after it.
    fn a_chain_with_a_payment_at_its_end(fake: &Fake, script: &ScriptBuf) {
        fake.chain
            .lock()
            .unwrap()
            .mine(vec![paying(script, 12_000, 7_000)]);
        for _ in 0..12 {
            fill(fake);
        }
    }

    #[tokio::test]
    async fn catching_up_with_filters_asks_for_the_blocks_that_match_not_each_block() {
        let fake = Fake::new(Chain::new(449));
        let (whole_dir, filters_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (whole, script) = watching_from_the_first(&fake, &whole_dir);
        let (filtered, same) = watching_from_the_first(&fake, &filters_dir);
        assert_eq!(script, same);
        a_chain_with_a_payment_at_its_end(&fake, &script);
        let tip = fake.chain.lock().unwrap().blocks.len() - 1;
        assert_eq!(tip, 461);

        // Every block whole: a request for each.
        let (asked, bytes, blocks) = catch_up(&fake, &whole, None).await;
        eprintln!("whole blocks: {asked} requests, {bytes} bytes, {blocks} blocks");
        assert_eq!(whole.silent_coins().unwrap().len(), 1);
        assert!(blocks >= 450, "{blocks}");

        // The filters of files and singles: the block that matches only.
        let server = block_server();
        let (more, fewer, matched) = catch_up(&fake, &filtered, Some(&server)).await;
        eprintln!("filters: {more} requests, {fewer} bytes, {matched} blocks");
        assert_eq!(filtered.silent_coins().unwrap().len(), 1);
        assert_eq!(filtered.silent_coins().unwrap()[0].value, 12_000);
        assert_eq!(matched, 1);
        assert!(more * 4 < asked, "{more} against {asked}");
        assert!(fewer * 2 < bytes, "{fewer} against {bytes}");
        let asked = fake.asked.lock().unwrap().clone();
        let files = |p: &&String| p.starts_with("cdn:filters/") && !p.contains("single");
        // The status once, a file of 200 for each 200 blocks far behind, the
        // others one by one: those near the tip.
        assert_eq!(asked.iter().filter(|p| *p == "cdn:status").count(), 1);
        assert_eq!(
            asked.iter().filter(files).collect::<Vec<_>>(),
            ["cdn:filters/0", "cdn:filters/200"]
        );
        let singles = asked.iter().filter(|p| p.contains("filters/single/"));
        assert_eq!(singles.count(), 462 - 400);
        assert!(!server.distrusted());

        // Caught up, a block arrives: its filter alone, none of a file.
        fake.chain
            .lock()
            .unwrap()
            .mine(vec![paying(&script, 5_000, 7_001)]);
        let (asked, _, blocks) = catch_up(&fake, &filtered, Some(&server)).await;
        assert_eq!((blocks, filtered.silent_coins().unwrap().len()), (1, 2));
        let seen = fake.asked.lock().unwrap().clone();
        assert!(
            seen.contains(&"cdn:filters/single/462".to_owned()),
            "{seen:?}"
        );
        assert!(!seen.iter().any(|p| files(&p)), "{seen:?}");
        assert!(asked < 10, "{asked}");
    }

    /// How many of what was asked were pages of hashes, and ranges of the block
    /// server's headers.
    fn pages_and_ranges(fake: &Fake) -> (usize, usize) {
        let asked = fake.asked.lock().unwrap();
        let pages = asked
            .iter()
            .filter(|p| p.starts_with("blocks/") && *p != "blocks/tip/height")
            .count();
        let ranges = asked
            .iter()
            .filter(|p| p.starts_with("cdn:headers/"))
            .count();
        (pages, ranges)
    }

    #[tokio::test]
    async fn the_hashes_of_blocks_come_from_the_headers_of_the_block_server_not_pages() {
        use crate::esplora::tests::Headers;
        let fake = Fake::new(Chain::new(449));
        let (pages_dir, headers_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (by_pages, script) = watching_from_the_first(&fake, &pages_dir);
        let (by_headers, _) = watching_from_the_first(&fake, &headers_dir);
        a_chain_with_a_payment_at_its_end(&fake, &script);

        // The server serves no headers: the Esplora's pages, ten blocks each.
        fake.cdn.lock().unwrap().headers = Headers::Off;
        let server = block_server();
        let (asked, bytes, _) = catch_up(&fake, &by_pages, Some(&server)).await;
        let (pages, ranges) = pages_and_ranges(&fake);
        eprintln!("hashes by pages: {asked} requests, {bytes} bytes, {pages} pages");
        assert_eq!(by_pages.silent_coins().unwrap().len(), 1);
        assert!(pages >= 45 && ranges > 0, "{pages} {ranges}");

        // Its headers: a range for the run, each slice asking the Esplora one
        // hash to be sure of it, and no page.
        fake.cdn.lock().unwrap().headers = Headers::Honest;
        let server = block_server();
        let (fewer, less, _) = catch_up(&fake, &by_headers, Some(&server)).await;
        let (pages, ranges) = pages_and_ranges(&fake);
        eprintln!("hashes by headers: {fewer} requests, {less} bytes, {ranges} ranges");
        assert_eq!(by_headers.silent_coins().unwrap().len(), 1);
        assert_eq!(pages, 0);
        assert_eq!(ranges, 1);
        assert!(fewer < asked, "{fewer} against {asked}");
        assert!(!server.distrusted());
    }

    #[tokio::test]
    async fn headers_that_do_not_link_or_end_at_the_esploras_hash_are_not_used_and_no_block_is_skipped(
    ) {
        use crate::esplora::tests::Headers;
        for what in ["unlinked", "another block", "behind"] {
            let fake = Fake::new(Chain::new(149));
            let dir = tempfile::tempdir().unwrap();
            let (wallet, script) = watching_from_the_first(&fake, &dir);
            a_chain_with_a_payment_at_its_end(&fake, &script);
            {
                let mut cdn = fake.cdn.lock().unwrap();
                match what {
                    "unlinked" => cdn.headers = Headers::Unlinked(70),
                    "another block" => cdn.headers = Headers::Another,
                    _ => cdn.lag = 10,
                }
            }
            let server = block_server();
            catch_up(&fake, &wallet, Some(&server)).await;
            let (pages, ranges) = pages_and_ranges(&fake);
            // The payment is found, whichever hashes were read.
            let coins = wallet.silent_coins().unwrap();
            assert_eq!(coins.len(), 1, "{what}");
            assert_eq!(coins[0].value, 12_000, "{what}");
            // The headers were asked for, and the Esplora's pages read for what
            // they did not give; one that is only behind is no lie.
            assert!(ranges > 0, "{what}");
            assert!(pages > 0, "{what}: {pages}");
            assert!(!server.distrusted(), "{what}");
            let asked = fake.asked.lock().unwrap();
            let heard = asked
                .iter()
                .filter(|p| p.starts_with("cdn:filters"))
                .count();
            // Its filters are no worse for it: those it has are read.
            assert!(heard > 0, "{what}: {heard}");
        }
    }

    #[tokio::test]
    async fn headers_past_what_the_block_server_has_are_not_asked_for_each_slice() {
        let fake = Fake::new(Chain::new(149));
        let dir = tempfile::tempdir().unwrap();
        let (wallet, script) = watching_from_the_first(&fake, &dir);
        a_chain_with_a_payment_at_its_end(&fake, &script);
        fake.cdn.lock().unwrap().lag = 3;
        let server = block_server();
        catch_up(&fake, &wallet, Some(&server)).await;
        assert_eq!(wallet.silent_coins().unwrap().len(), 1);
        // Caught up, blocks arrive the server has not yet: their hashes are
        // the Esplora's, the server's headers not asked past what it has.
        for n in 0..3 {
            fill(&fake);
            catch_up(&fake, &wallet, Some(&server)).await;
            let tip = fake.chain.lock().unwrap().blocks.len() as u32 - 1;
            let asked = fake.asked.lock().unwrap();
            let past: Vec<_> = asked
                .iter()
                .filter_map(|p| {
                    let (start, bytes) = p.strip_prefix("cdn:headers/")?.split_once(" bytes=")?;
                    let (from, _) = bytes.split_once('-')?;
                    // A header is 80 bytes.
                    let first = start.parse::<u32>().ok()? + from.parse::<u32>().ok()? / 80;
                    (first > tip - 3).then_some(p.clone())
                })
                .collect();
            assert!(past.is_empty(), "block {n}: {past:?}");
            assert!(!server.distrusted() && !server.cooling());
        }
    }

    #[tokio::test]
    async fn a_block_server_that_fails_lags_or_serves_another_chain_leaves_whole_blocks() {
        use crate::esplora::tests::CdnMode;
        for (what, wanted) in [
            ("down", true),
            ("hanging", true),
            ("lagging", true),
            ("another chain", false),
        ] {
            let fake = Fake::new(Chain::new(149));
            let dir = tempfile::tempdir().unwrap();
            let (wallet, script) = watching_from_the_first(&fake, &dir);
            a_chain_with_a_payment_at_its_end(&fake, &script);
            {
                let mut cdn = fake.cdn.lock().unwrap();
                match what {
                    "down" => cdn.mode = CdnMode::Down,
                    "hanging" => cdn.mode = CdnMode::Hang,
                    "lagging" => cdn.lag = 1_000,
                    _ => cdn.name = "signet",
                }
            }
            let server = block_server();
            let (_, _, blocks) = catch_up(&fake, &wallet, Some(&server)).await;
            // The payment is found, from whole blocks.
            assert_eq!(wallet.silent_coins().unwrap().len(), 1, "{what}");
            assert!(blocks >= 150, "{what}: {blocks}");
            // One of another chain is not asked again for the session, nor,
            // for a while, one that fails (refuses, or does not answer in
            // time): not each slice, which would lose the time each takes.
            // One that is only behind is asked its status each slice.
            assert_eq!(server.distrusted(), !wanted, "{what}");
            let asked = fake.asked.lock().unwrap();
            // The first request it fails is the only one it is asked: the
            // headers' for one that does not answer, as they come first.
            let asks = match what {
                "hanging" => asked.iter().filter(|p| p.starts_with("cdn:")).count(),
                _ => asked.iter().filter(|p| *p == "cdn:status").count(),
            };
            assert_eq!(asks == 1, what != "lagging", "{what}: {asks}");
            assert!(
                !asked.iter().any(|p| p.starts_with("cdn:filters")),
                "{what}"
            );
        }
    }

    #[tokio::test]
    async fn a_filter_that_is_not_its_blocks_is_not_trusted_again_and_blocks_are_read_whole() {
        use crate::esplora::tests::CdnMode;
        let fake = Fake::new(Chain::new(30));
        let dir = tempfile::tempdir().unwrap();
        let (wallet, script) = watching_from_the_first(&fake, &dir);
        // Block 30 pays the wallet and another script, its filter says only
        // the first: it matches, the block is read, and does not agree.
        let other = bitcoin::ScriptBuf::from_bytes(vec![0x51, 0x20, 9, 9, 9, 9]);
        fake.chain.lock().unwrap().mine(vec![
            paying(&script, 4_000, 7_100),
            paying(&other, 1_000, 7_101),
        ]);
        fake.cdn.lock().unwrap().mode = CdnMode::Only(script.clone());
        let server = block_server();
        let (_, _, blocks) = catch_up(&fake, &wallet, Some(&server)).await;
        assert_eq!(blocks, 1);
        assert_eq!(wallet.silent_coins().unwrap().len(), 1);
        assert!(server.distrusted());
        // The next payment, past what the server hides or not, is found:
        // every block is read whole from then on.
        for _ in 0..3 {
            fill(&fake);
        }
        fake.chain
            .lock()
            .unwrap()
            .mine(vec![paying(&script, 6_000, 7_102)]);
        let (_, _, blocks) = catch_up(&fake, &wallet, Some(&server)).await;
        assert!(blocks >= 4, "{blocks}");
        let values: Vec<u64> = wallet
            .silent_coins()
            .unwrap()
            .iter()
            .map(|c| c.value)
            .collect();
        assert_eq!(values.len(), 2, "{values:?}");
    }

    #[tokio::test]
    async fn a_scan_held_at_a_stale_tip_finds_the_coin_once_the_tip_is_read_again_with_no_rescan() {
        // The chain as a source whose tip the browser kept answers it: five
        // blocks, the wallet "caught up" and the payment on its way.
        let real = Fake::new(Chain::new(6));
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&real, &dir);
        wallet.watch_silent(None, 5).unwrap();
        bitcoin_code(&wallet, None).unwrap();
        let stale = Fake::new(Chain {
            blocks: real.chain.lock().unwrap().blocks.clone(),
        });
        let script = wallet.fallback_address().unwrap().script_pubkey();
        // It confirms in block 6, and four more follow.
        let tx = paying(&script, 210_000, 99);
        real.chain.lock().unwrap().mine(vec![tx.clone()]);
        for _ in 0..4 {
            fill(&real);
        }
        // Read at the tip it was cached at, the wallet looks in nothing more,
        // and says it is caught up: its mempool is asked for, and says nothing.
        let held = scan(&wallet, &esplora(&stale), None, 36).await.unwrap();
        assert!(held.next > held.height);
        assert!(wallet.silent_coins().unwrap().is_empty());
        assert!(incoming(&wallet, &esplora(&stale))
            .await
            .unwrap()
            .is_empty());
        // The tip read afresh: the blocks since are looked in from where it
        // stood, the coin found and in the balance. No rescan is asked for.
        let marker = wallet.silent_next().unwrap();
        assert_eq!(marker, Some(held.next));
        let read = scan(&wallet, &esplora(&real), None, 36).await.unwrap();
        assert_eq!((read.found, read.found_value), (1, 210_000));
        assert_eq!(read.next, 11);
        let mut balance = Balance::default();
        count_coins(&wallet, &mut balance).unwrap();
        assert_eq!(balance.onchain, 210_000);
    }

    #[test]
    fn refunds_are_looked_for_each_few_blocks_and_late_ones_each_day() {
        let mut looked = HashMap::new();
        assert!(refund_turn(&mut looked, "a", 100, 101));
        assert!(!refund_turn(&mut looked, "a", 100, 105));
        assert!(refund_turn(&mut looked, "a", 100, 107));
        let late = 100 + REFUND_BLOCKS + 1;
        assert!(refund_turn(&mut looked, "b", 100, late));
        assert!(!refund_turn(&mut looked, "b", 100, late + 143));
        assert!(refund_turn(&mut looked, "b", 100, late + 144));
    }

    /// What a contract holds is in the balance as on Android: the coin that
    /// pays for its funding shows as its change to come, not as moving to
    /// notes; and, once F is in a block (its coin is no more the wallet's),
    /// her part funded stays in until the hub issues it as notes. What it
    /// protects of the notes held (`covered_msat`) needs an opening the
    /// holder can read, which only a contract opened with a hub has: the
    /// mobile core's tests and the end to end suites check that.
    #[cfg(feature = "vaults")]
    #[tokio::test]
    async fn what_a_contract_holds_is_in_the_balance_as_it_is_on_android() {
        use licash_contracts::holder;
        let fake = Fake::new(Chain::new(3));
        *fake.estimates.lock().unwrap() = Some("{}".into());
        let dir = tempfile::tempdir().unwrap();
        let wallet = wallet(&fake, &dir);
        pay_to(&wallet, &fake, 50_000);
        wallet.watch_silent(None, 1).unwrap();
        let chain = crate::esplora::tests::esplora(&fake);
        while scan(&wallet, &chain, None, 36).await.unwrap().next <= 3 {}
        let coin = wallet.silent_coins().unwrap()[0].outpoint;
        holder::seed_contract(wallet.path(), "https://hub.test", &Default::default()).unwrap();
        let held = |wallet: &Wallet<Fake>| {
            let mut balance = Balance::default();
            count_held(wallet, 100, &mut balance).unwrap();
            balance
        };
        let before = held(&wallet);
        assert_eq!(
            (before.onchain, before.moving, before.opening),
            (50_000, 0, 0)
        );

        // F signed, in the mempool: its coin less the price is to come.
        let to = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::from_byte_array([5; 20]));
        let to = bitcoin::Address::from_script(&to, bitcoin::Network::Regtest).unwrap();
        let sent = crate::sending::send(
            &wallet,
            &chain,
            1_000,
            &coin.to_string(),
            &to.to_string(),
            1.0,
        )
        .await
        .unwrap();
        let funding: Txid = sent.txid.parse().unwrap();
        let db = rusqlite::Connection::open(wallet.path()).unwrap();
        // Its spend is the contract's funding, not a send to an address.
        db.execute("DROP TABLE coin_sends", []).unwrap();
        db.execute(
            "UPDATE contracts SET funding = ?1",
            [bitcoin::consensus::serialize(&funding)],
        )
        .unwrap();
        let contract = holder::list(wallet.path()).unwrap().remove(0);
        let during = held(&wallet);
        assert_eq!(
            (during.onchain, during.moving, during.opening),
            (0, 0, 50_000 - contract.price)
        );

        // F in a block, her part of 10 000 sat funded, its notes not issued.
        let tx = wallet.silent_spends().unwrap().remove(0);
        fake.chain.lock().unwrap().mine(vec![tx]);
        let chain = crate::esplora::tests::esplora(&fake);
        while scan(&wallet, &chain, None, 36).await.unwrap().next <= 4 {}
        db.execute(
            "INSERT INTO contract_funded (id, amount) VALUES (?1, 10000)",
            [contract.id],
        )
        .unwrap();
        let after = held(&wallet);
        assert_eq!((after.moving, after.opening), (0, 10_000));

        // Received: they are notes now, no more counted here.
        db.execute("UPDATE contract_funded SET received_at = 1", [])
            .unwrap();
        assert_eq!(held(&wallet).opening, 0);
    }
}
