//! Recovery contracts with the hubs trusted, opened from a coin of the
//! wallet's on Bitcoin, carried on and watched as the chain moves: each
//! protects the wallet's notes at its hub, up to its cap, until its last
//! block to recover in; its collateral returns to the hub at its close.
//! There is no closing one sooner: the notes it protects are cashed out
//! instead, and it lapses.
//!
//! Kept in the wallet's file, `wallet.sqlite`, and in `contracts/` beside it,
//! made only once a first contract is asked for.
//!
//! What is read of the SDK's wallet on any transport ([`quote`], [`offer`],
//! [`listed`], [`contracting_hub`], [`fee_coin_of`]) and the records
//! built of what the holder keeps are shared with the browser's wallet;
//! opening, closing and carrying on are the native wallet's.

use std::collections::{HashMap, HashSet};
#[cfg(feature = "native")]
use std::sync::{atomic::Ordering, Arc, PoisonError};

use bitcoin::{OutPoint, Txid};
#[cfg(feature = "native")]
use licash_contracts::holder::Ask;
use licash_contracts::holder::{self, Fate, Phase};
use licash_wallet::Transport;

use super::stats::Held;
#[cfg(feature = "native")]
use super::{deep, Wallet};
use crate::history::issued_receipts;
#[cfg(feature = "native")]
use crate::{chain::Chain, ChainSource, Details};
use crate::{
    Activity, Balance, Contract, ContractOffer, ContractQuote, ContractState, DepositCoin, Kind,
    LicashError, NoOffer, OpeningStep, PayoutQuote, State, Transfer,
};

/// The coin on Bitcoin held back, best effort, for the fees of a forced
/// close while a contract runs ([`Wallet::fee_coin`]): the smallest of
/// hers of this much at least, as a Lightning node keeps a coin for its
/// channels' closes.
const FEE_COIN: u64 = 100_000;

/// How large an instance of a contract's opening is, about: her wallet
/// uploads each the hub keeps.
const INSTANCE: u64 = 25_100_000;

/// What opening a contract sends, in bytes, about: the `kept` instances
/// the hub keeps of its quote's.
fn upload(kept: u16) -> u64 {
    u64::from(kept) * INSTANCE
}

/// Recovery contracts.
#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// Stop trusting an unused hub, keeping its history and pinned keys.
    pub fn remove_hub(&self, url: String) -> Result<(), LicashError> {
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        holder::check_hub_removal(&self.wallet, &url, self.tip()).map_err(LicashError::invalid)?;
        self.wallet.remove_hub(&url)?;
        self.onions();
        Ok(())
    }

    /// Tell the wallet of `chain`, to check the checkpoints of the locks
    /// paying her against before it reveals their preimages: nothing is
    /// asked of it here. Without it, a payment its contracts protect is
    /// not accepted. Cheap, and as often as is wanted.
    pub fn see_chain(&self, chain: Arc<dyn ChainSource>) {
        let chain = Chain(chain, self.wallet.network());
        holder::activation::see_chain(&self.wallet, chain);
    }

    pub fn contract_inspection(
        &self,
        id: String,
    ) -> Result<crate::ContractInspection, LicashError> {
        inspection(&self.wallet, self.tip(), &id)
    }

    /// What opening a contract at `hub`, a hub trusted, costs now, as it
    /// offers, and the coin on Bitcoin that would pay it.
    pub fn contract_quote(&self, hub: String) -> Result<ContractQuote, LicashError> {
        self.operation(quote(&self.wallet, self.tip(), &hub))
    }

    /// The contract to offer the wallet, if any: for its largest coin on
    /// Bitcoin, at the trusted hub letting it choose terms that protects
    /// the most for the least (`best`), none at a hub it has one live or
    /// being opened, or forced closed and not over (`busy`). Its quote, at first of the suggested terms; opened
    /// only once she accepts them ([`Wallet::open_chosen_contract`]). Else
    /// why none is ([`NoOffer`]): no hub offers one, none takes the coin
    /// for half of it at most ([`holder::fees::costly`]), or none answers.
    /// Never of the coin held back for fees (`Wallet::fee_coin`).
    pub fn contract_offer(&self) -> Result<ContractOffer, LicashError> {
        self.operation(offer(&self.wallet, self.tip()))
    }

    /// Open a contract at `hub`, a hub trusted, closing `blocks` from now
    /// (by default, half a year, within its range), for at most `max_price` (by
    /// default, what its info says), broadcasting its funding through
    /// `chain`: the contract, confirming once its funding is signed.
    /// Paid from the smallest coin on Bitcoin that pays it, its change
    /// back to the wallet on Bitcoin. Takes minutes: its uploads are
    /// large. One at a time; under way, [`Wallet::resume_contracts`]
    /// carries it on.
    pub fn open_contract(
        &self,
        chain: Arc<dyn ChainSource>,
        hub: String,
        blocks: Option<u32>,
        max_price: Option<u64>,
    ) -> Result<Contract, LicashError> {
        let (hub, terms) = self.contracting_hub(&hub)?;
        let ask = Ask {
            blocks: blocks.unwrap_or(terms.range.suggested_blocks()),
            max_price: max_price.unwrap_or(u64::MAX),
            cap: None,
            inbound: 0,
            deposit: None,
            setup: None,
        };
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.opened(chain, &hub, ask)
    }

    /// Open a contract at `hub`, a hub trusted that lets the wallet
    /// choose (its terms' range), protecting `cap` sat at least and closing
    /// `blocks` from now, for at most `max_price`, paid from `coin`
    /// (`txid:vout`; by default the smallest that a contract takes whole),
    /// as [`Wallet::open_contract`]. The coin is spent whole: it pays the
    /// price and funds the rest of her part of the contract, issued her as
    /// notes at the hub once its funding is buried ([`crate::contract_fit`]
    /// says what contract a coin takes, and the cap with the inbound she
    /// asks of the hub past her part). No change comes back from it.
    pub fn open_chosen_contract(
        &self,
        chain: Arc<dyn ChainSource>,
        hub: String,
        cap: u64,
        blocks: u32,
        max_price: u64,
        coin: Option<String>,
    ) -> Result<Contract, LicashError> {
        let (hub, _) = self.contracting_hub(&hub)?;
        let cap = u32::try_from(cap)
            .map_err(|_| LicashError::invalid(format!("a cap of {cap} sat: too large")))?;
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let deposit = coin
            .map(|coin| {
                coin.parse::<OutPoint>()
                    .map_err(|e| LicashError::invalid(format!("a coin {coin}: {e}")))
            })
            .transpose()?;
        let ask = Ask {
            blocks,
            max_price,
            cap: Some(cap),
            inbound: 0,
            deposit,
            setup: None,
        };
        self.opened(chain, &hub, ask)
    }

    /// What a contract at `hub` costs paid for with notes, for a wallet with
    /// no coin on Bitcoin to open it with: a coin worth its price and a
    /// small part of it the wallet's (the hub funding the rest), or `worth`
    /// sat at least, the rest of it her part, paid out to
    /// the wallet's own address from notes at `from` (by default, the hub
    /// trusted holding the most) through the swap provider announced on the
    /// relays the hubs name that asks least: the smallest contract of `cap`
    /// at least (by default, the smallest), closing `blocks` from now (by
    /// default, half a year, within its range). Notes on Lightning are received at a
    /// hub first. [`Wallet::open_paid_contract`] pays it, at no higher
    /// price.
    pub fn paid_contract_quote(
        &self,
        hub: String,
        from: Option<String>,
        cap: Option<u64>,
        blocks: Option<u32>,
        worth: Option<u64>,
    ) -> Result<PaidContractQuote, LicashError> {
        let _timed = crate::log::timed("paid_contract_quote");
        let (hub, terms) = self.contracting_hub(&hub)?;
        let cap = cap
            .map(|c| u32::try_from(c).map_err(|_| LicashError::invalid(format!("a cap of {c}"))))
            .transpose()?;
        let ask = Ask {
            blocks: blocks.unwrap_or(terms.range.suggested_blocks()),
            max_price: u64::MAX,
            cap,
            inbound: 0,
            deposit: None,
            setup: None,
        };
        // As large as a provider pays out at least, the rest hers.
        let to = self.wallet.fallback_address()?.to_string();
        let floor = match &from {
            Some(from) => self.payout_least(&to, from)?,
            None => self.payout_least(&to, &crate::payouts::richest(&self.wallet)?)?,
        };
        let floor = floor.unwrap_or(0).max(worth.unwrap_or(0));
        let coin = holder::paid::coin(&self.wallet, &hub, ask.clone(), floor);
        let coin = self.operation(coin).map_err(unavailable)?;
        let payout = self.payout_quote(coin.to.clone(), Some(coin.value), from)?;
        Ok(PaidContractQuote {
            hub,
            blocks: ask.blocks,
            least: cap.map(u64::from),
            value: coin.value,
            price: coin.price,
            cap: u64::from(coin.fit.cap),
            funded: u64::from(coin.fit.funded),
            payout,
        })
    }

    /// Pay for a contract as `quote` says, costing at most its payout's
    /// fee: the payout made, under way as any, and the contract opened on
    /// its coin by [`Wallet::resume_contracts`] once the wallet found it;
    /// should it not, the coin stays the wallet's. Refused if the hub's
    /// terms changed since: to be quoted again.
    pub fn open_paid_contract(
        &self,
        quote: PaidContractQuote,
    ) -> Result<PaidContract, LicashError> {
        let _timed = crate::log::timed("open_paid_contract");
        let (hub, _) = self.contracting_hub(&quote.hub)?;
        let cap = quote.least.and_then(|c| u32::try_from(c).ok());
        let ask = Ask {
            blocks: quote.blocks,
            max_price: quote.price,
            cap,
            inbound: 0,
            deposit: None,
            setup: None,
        };
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // The coin quoted, of the contract quoted: the hub's terms the same.
        let coin = holder::paid::coin_worth(&self.wallet, &hub, ask, quote.value);
        let coin = self.operation(coin).map_err(unavailable)?;
        let fitted = (u64::from(coin.fit.cap), u64::from(coin.fit.funded));
        if fitted != (quote.cap, quote.funded) || coin.to != quote.payout.address {
            return Err(LicashError::invalid(format!(
                "a coin of {} sat now opens a contract of {} sat, not {}: ask again",
                quote.value, fitted.0, quote.cap
            )));
        }
        let ticketed = self.ticketed(&quote.payout)?;
        let paid = holder::paid::pay(&self.wallet, self.wallet.path(), &coin, &ticketed);
        let paid = deep(|| self.operation(paid)).map_err(unavailable)?;
        tracing::info!(ticket = %paid.ticket, %hub, value = paid.value, "paying for a contract's coin");
        Ok(PaidContract {
            ticket: paid.ticket,
            hub,
            value: paid.value,
        })
    }

    /// The contracts paid for with notes not opened yet, nor given up: each
    /// waits for its payout's coin, then opens on it as
    /// [`Wallet::resume_contracts`] carries it on. The oldest first.
    pub fn paid_contracts(&self) -> Result<Vec<PaidContract>, LicashError> {
        paid(self.wallet.path())
    }

    /// The contracts, the newest first, as last seen.
    pub fn contracts(&self) -> Result<Vec<Contract>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        self.listed(&all)
    }

    /// Carry on with the contracts being opened, see where the funding of
    /// each signed stands on `chain`, and carry on those forced closed:
    /// every contract, the newest first. While one is being opened, as
    /// last seen.
    pub fn resume_contracts(
        &self,
        chain: Arc<dyn ChainSource>,
    ) -> Result<Vec<Contract>, LicashError> {
        let Ok(_contracting) = self.contracting.try_lock() else {
            return self.contracts();
        };
        let chain = Chain(chain, self.wallet.network());
        if let Ok(tip) = self.runtime.block_on(licash_wallet::Blocks::height(&chain)) {
            self.saw(tip);
        }
        // What the checkpoints of the locks paying her are checked against,
        // before their preimages are revealed.
        holder::activation::see_chain(&self.wallet, chain.clone());
        let all = deep(|| {
            let all = holder::resume(&self.wallet, &chain, self.wallet.path());
            self.runtime.block_on(all)
        });
        // Carried on even if the others could not be: a forced close
        // has deadlines of its own. Its fees paid out of notes first, if
        // its coins pay too little.
        self.fund_recoveries(&chain);
        self.advance_recoveries(&chain);
        self.listed(&all.map_err(unavailable)?)
    }
}

#[cfg(feature = "native")]
impl Wallet {
    /// Open a contract at `hub` as `ask`ed, through `chain`, the wallet
    /// contracting.
    fn opened(
        &self,
        chain: Arc<dyn ChainSource>,
        hub: &str,
        ask: Ask,
    ) -> Result<Contract, LicashError> {
        let chain = Chain(chain, self.wallet.network());
        let tip = self.operation(licash_wallet::Blocks::height(&chain));
        self.saw(tip.map_err(|reason| LicashError::Unavailable { reason })?);
        let opened = deep(|| {
            let opened = holder::open_with(&self.wallet, &chain, self.wallet.path(), hub, ask);
            self.operation(opened)
        });
        let opened = opened.map_err(unavailable)?;
        // Protecting nothing before its funding is buried.
        let reserve = holder::reserves(self.wallet.path(), std::slice::from_ref(&opened))
            .map_err(failed)?
            .get(&opened.id)
            .copied();
        Ok(self.contract(&opened, 0, reserve))
    }

    /// `hub`, a hub trusted that opens contracts, by its URL as contracts
    /// keep it, and its terms as its info says.
    fn contracting_hub(&self, hub: &str) -> Result<(String, licash_api::Contracts), LicashError> {
        contracting_hub(&self.wallet, hub)
    }

    /// The chain's height, as last seen at least: 0 if never.
    pub(super) fn saw(&self, tip: u32) {
        self.tip.fetch_max(tip, Ordering::Relaxed);
        // What its protected locks' preimages are revealed against.
        self.wallet.saw_tip(tip);
    }

    /// The chain's height as the wallet last saw it, or the last block it
    /// looked in: 0 if neither is known.
    pub(super) fn tip(&self) -> u32 {
        let looked = self.wallet.silent_next().ok().flatten();
        let looked = looked.map_or(0, |next| next.saturating_sub(1));
        self.tip.load(Ordering::Relaxed).max(looked)
    }

    /// `all`, each with what it protects of the notes held now.
    fn listed(&self, all: &[holder::Contract]) -> Result<Vec<Contract>, LicashError> {
        listed(&self.wallet, self.tip(), all)
    }

    fn contract(&self, c: &holder::Contract, covers: u64, reserve: Option<u64>) -> Contract {
        contract_record(&self.wallet, self.tip(), c, covers, reserve)
    }

    /// Of `balance`, `held` at each hub, what contracts protect, and what
    /// the contracts being opened hold on Bitcoin: its `covered` and
    /// `opening`. `reserved` are the coins of the wallet's that pending
    /// transactions spend, by those transactions' ids, with their values.
    pub(super) fn contracted(
        &self,
        balance: &mut Balance,
        _held: &[licash_wallet::Balance],
        reserved: &[(Txid, u64)],
    ) -> Result<(), LicashError> {
        contracted_balance(&self.wallet, self.tip(), balance, reserved)
    }

    /// The transactions contracts paid the wallet back by as they closed,
    /// each with its contract's hub: closed early with the hub, or forced
    /// closed. A coin of one is the wallet's own money back, not a payment.
    pub(super) fn returning(&self) -> Result<HashMap<Txid, String>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        let recovered: Vec<_> = holder::recovery::recoveries(self.wallet.path())
            .map_err(failed)?
            .into_iter()
            .map(|r| {
                (
                    r.id,
                    [r.fold, r.payout, r.sweep].into_iter().flatten().collect(),
                )
            })
            .collect();
        Ok(returned(&all, &recovered))
    }

    /// Every contract, as a line of the history ([`activity`]).
    pub(super) fn contract_activities(&self) -> Result<Vec<Activity>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        let reserves = holder::reserves(self.wallet.path(), &all).map_err(failed)?;
        Ok(all
            .iter()
            .map(|c| activity(c, reserves.get(&c.id).copied()))
            .collect())
    }

    /// What the contracts hold of her money besides her coins and notes, for
    /// the balance's past to count ([`held_in_contracts`]).
    pub(super) fn held_in_contracts(
        &self,
        time_of: &dyn Fn(u32) -> Option<i64>,
    ) -> Result<Vec<Held>, LicashError> {
        held_in_contracts(&self.wallet, self.tip(), time_of)
    }

    /// The coins that paid for the fundings of contracts, with their
    /// values: the contracts' own records say them for good, while the
    /// wallet lists a coin only until its spend is in a block.
    pub(super) fn deposit_coins(&self) -> Result<Vec<(OutPoint, u64)>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        Ok(deposit_coins(&all))
    }

    /// More of the line of the history of the contract `id`, if any.
    pub(super) fn contract_details(&self, id: &str) -> Result<Option<Details>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        let found = all.into_iter().find(|c| hex(&c.id) == id);
        Ok(found.map(|c| Details::Contract {
            hub: c.hub,
            funding: c.funding.map(|f| f.to_string()),
        }))
    }

    /// The transactions funding contracts, those signed: their change is
    /// the wallet's, to keep on Bitcoin.
    pub(super) fn fundings(&self) -> Result<Vec<Txid>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        Ok(all.iter().filter_map(|c| c.funding).collect())
    }

    /// The coins contracts being opened will deposit, not reserved for
    /// their funding yet: no move is to take them. Those older than an
    /// opening may take ([`holder::OPENS_WITHIN`]), given up, keep none.
    pub(super) fn opening_coins(&self) -> Result<Vec<OutPoint>, LicashError> {
        let all = holder::list(self.wallet.path()).map_err(failed)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let opening = all.iter().filter(|c| {
            c.abandoned.is_none()
                && c.phase < Phase::Funded
                && now - c.created_at < holder::OPENS_WITHIN
        });
        Ok(opening.map(|c| c.deposit).collect())
    }

    /// The coin on Bitcoin held back for a forced close's fees, with its
    /// value, if any: while a contract runs, or one forced closed is not
    /// over ([`busy`]), her smallest free coin of [`FEE_COIN`] at least.
    /// Best effort and kept nowhere: neither offered for a contract nor
    /// moved to notes on its own, but hers to spend when she says, and
    /// the forced close's to pay with.
    pub(super) fn fee_coin(&self) -> Result<Option<(OutPoint, u64)>, LicashError> {
        fee_coin_of(&self.wallet, self.tip())
    }
}

/// The contracts paid for with notes not opened yet, nor given up, kept in
/// the file of the wallet `path`: each waits for its payout's coin. The
/// oldest first.
pub fn paid(path: &std::path::Path) -> Result<Vec<PaidContract>, LicashError> {
    let all = holder::paid::list(path).map_err(failed)?;
    Ok(all
        .into_iter()
        .filter(|p| p.ended.is_none())
        .map(|p| PaidContract {
            ticket: p.ticket,
            hub: p.hub,
            value: p.value,
        })
        .collect())
}

/// The signed financial layout and technical details of contract `id` (in
/// hex), `tip` being the chain's height.
pub fn inspection<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    id: &str,
) -> Result<crate::ContractInspection, LicashError> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(id, &mut bytes).map_err(|_| LicashError::invalid("not a contract id"))?;
    let info = holder::inspect(wallet, wallet.path(), &bytes, tip).map_err(failed)?;
    Ok(crate::ContractInspection {
        address: info.address,
        locked: info.locked,
        payout_pool: info.payout_pool,
        holder_reserve: info.holder_reserve,
        hub_reserve: info.hub_reserve,
        claim_limit: info.claim_limit,
        note_limit: info.note_limit,
        keyset: info.keyset,
        graph_version: info.graph_version,
        program: info.program,
        payout_unit: info.payout_unit,
        smallest_output: info.smallest_output,
        extra_output: info.extra_output,
    })
}

/// `hub`, a hub trusted that opens contracts, by its URL as contracts
/// keep it, and its terms as its info says.
pub fn contracting_hub<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    hub: &str,
) -> Result<(String, licash_api::Contracts), LicashError> {
    let hub = hub.trim().trim_end_matches('/');
    let trusted = wallet.hubs()?.into_iter();
    let mut trusted = trusted.filter(|(url, _)| url.trim_end_matches('/') == hub);
    let Some((_, info)) = trusted.next() else {
        return Err(LicashError::invalid(format!("{hub} is no hub you use")));
    };
    match info.contracts {
        Some(terms) => {
            check_range(&terms.range)?;
            Ok((hub.to_owned(), terms))
        }
        None => Err(LicashError::invalid(format!("{hub} opens no contracts"))),
    }
}

/// The coin on Bitcoin held back for a forced close's fees, with its
/// value, if any, `tip` being the chain's height: while a contract runs,
/// or one forced closed is not over ([`busy`]), her smallest free coin of
/// [`FEE_COIN`] at least. Best effort and kept nowhere: neither offered
/// for a contract nor moved to notes on its own, but hers to spend when
/// she says, and the forced close's to pay with.
pub fn fee_coin_of<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
) -> Result<Option<(OutPoint, u64)>, LicashError> {
    let all = holder::list(wallet.path()).map_err(failed)?;
    if all.is_empty() {
        return Ok(None);
    }
    let over: HashSet<[u8; 32]> = holder::recovery::recoveries(wallet.path())
        .map_err(failed)?
        .into_iter()
        .filter(|r| r.stage.over())
        .map(|r| r.id)
        .collect();
    let running = !busy(&all, tip, &over).is_empty();
    let coins = holder::coins(wallet, wallet.path()).map_err(failed)?;
    Ok(fee_coin(&coins, running).map(|c| (c.outpoint, c.value)))
}

/// What opening a contract at `hub`, a hub trusted, costs now, as it
/// offers, and the coin on Bitcoin that would pay it, `tip` being the
/// chain's height.
pub async fn quote<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    hub: &str,
) -> Result<ContractQuote, LicashError> {
    quoted(wallet, tip, hub).await?.ok_or_else(|| {
        LicashError::invalid(format!(
            "{hub} offers no contract long enough to be of use ({} blocks)",
            holder::least_useful(wallet.network())
        ))
    })
}

/// [`quote`], or none if the longest contract the hub offers leaves under
/// [`holder::least_useful`] blocks to pay in ([`holder::least_blocks`]).
async fn quoted<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    hub: &str,
) -> Result<Option<ContractQuote>, LicashError> {
    let (hub, terms) = contracting_hub(wallet, hub)?;
    let trust = licash_contracts::trust(wallet.network());
    let trust = trust.map_err(|e| LicashError::invalid(format!("{e:#}")))?;
    let range = terms.range;
    let coins = holder::coins(wallet, wallet.path()).map_err(failed)?;
    // Of hers, those to suggest: all but the one held back for fees.
    let fee_coin = fee_coin_of(wallet, tip)?.map(|(coin, _)| coin);
    let spare: Vec<_> = (coins.iter())
        .filter(|c| Some(c.outpoint) != fee_coin)
        .cloned()
        .collect();
    let largest = spare.first().map(|c| c.value);
    let (suggested_cap, suggested_blocks) = suggested(&range, largest);
    // Its least contract over the suggested blocks, all of it hers.
    let offer = holder::least_offer(wallet, &hub, &range, suggested_blocks)
        .await
        .map_err(unavailable)?;
    let price = offer.price();
    let blocks = offer.bounds.lock;
    let after_assert = holder::after_assert(&offer.quote);
    // Of use to her only until the lock guard refuses a full lock there.
    let (margin, lock) = (lock_margin(wallet), lock_blocks(wallet, &hub));
    let lost_blocks = holder::useless_blocks(&offer, margin, lock);
    let least = holder::least_blocks(wallet.network(), &offer, margin, lock);
    if least > range.max_blocks {
        return Ok(None);
    }
    let shown = licash_api::ContractRange {
        min_blocks: range.min_blocks.max(least),
        ..range
    };
    // The coin that would pay one: the smallest a contract takes whole.
    let coin = holder::smallest_fit(
        spare,
        &holder::Pricing::of(&terms),
        blocks,
        offer.quote.graph.dust,
        range.min_cap,
        0,
    )
    .map(|(coin, _)| coin);
    Ok(Some(ContractQuote {
        hub,
        price,
        cap: u64::from(offer.quote.cap),
        blocks,
        protects_for: blocks.saturating_sub(after_assert),
        mock: trust.mock,
        coin: coin.map(|c| c.value),
        download: upload(offer.quote.recipe.kept),
        range: Some(shown.into()),
        after_assert,
        lost_blocks,
        coins: coins
            .iter()
            .map(|c| DepositCoin {
                outpoint: c.outpoint.to_string(),
                value: c.value,
            })
            .collect(),
        suggested_cap: u64::from(suggested_cap),
        suggested_blocks: suggested_blocks.max(shown.min_blocks),
        dust: offer.quote.graph.dust,
        exit_blocks: holder::windows(&offer).exit_blocks(),
        costly: costly_coins(&range, suggested_blocks, &coins),
    }))
}

/// The exit margin the lock guard plans with: her consent's, or none
/// without it ([`holder::exit::guard_locks`]).
fn lock_margin<T: Transport>(wallet: &licash_wallet::Wallet<T>) -> u32 {
    let consent = super::exits::consent(wallet.path());
    consent.ok().flatten().map_or(0, |c| c.exit_margin)
}

/// The blocks a lock at `hub` lasts at most ([`holder::exit::full_lock`]):
/// none if it takes no locks.
fn lock_blocks<T: Transport>(wallet: &licash_wallet::Wallet<T>, hub: &str) -> u32 {
    let hubs = wallet.hubs().unwrap_or_default();
    let at = |url: &str| url.trim_end_matches('/') == hub.trim_end_matches('/');
    (hubs.iter())
        .find(|(url, _)| at(url))
        .and_then(|(_, info)| info.locks.as_ref())
        .map_or(0, holder::exit::full_lock)
}

/// Of `coins`, the outpoints of those a contract within `range` over
/// `blocks` costs too much of, as [`best`] weighs it.
fn costly_coins(
    range: &licash_api::ContractRange,
    blocks: u32,
    coins: &[licash_wallet::SilentCoin],
) -> Vec<String> {
    (coins.iter())
        .filter(|c| {
            absorbing(range, blocks, c.value).is_some_and(|fitted| {
                let price = range.price(fitted.cap, blocks, fitted.funded);
                holder::fees::costly(price, range.reserve, c.value).is_some()
            })
        })
        .map(|c| c.outpoint.to_string())
        .collect()
}

/// The contract to offer the wallet, if any: for its largest coin on
/// Bitcoin, at the trusted hub letting it choose terms that protects the
/// most for the least (`best`), none at a hub it has one live or being
/// opened, or forced closed and not over (`busy`). Its quote, at first of
/// the suggested terms; opened only once she accepts them. Else why none
/// is ([`NoOffer`]): no hub offers one, none takes the coin for half of it
/// at most ([`holder::fees::costly`]), or none answers. Never of the coin
/// held back for fees ([`fee_coin_of`]). `tip` is the chain's height.
pub async fn offer<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
) -> Result<ContractOffer, LicashError> {
    let all = holder::list(wallet.path()).map_err(failed)?;
    let over: HashSet<[u8; 32]> = holder::recovery::recoveries(wallet.path())
        .map_err(failed)?
        .into_iter()
        .filter(|r| r.stage.over())
        .map(|r| r.id)
        .collect();
    let busy = busy(&all, tip, &over);
    let coins = holder::coins(wallet, wallet.path()).map_err(failed)?;
    let fee_coin = fee_coin(&coins, !busy.is_empty()).map(|c| c.outpoint);
    let mut spare = coins.iter().filter(|c| Some(c.outpoint) != fee_coin);
    let not = |why| Ok(ContractOffer::NotOffered { why });
    let Some(coin) = spare.next().map(|c| c.value) else {
        return not(NoOffer::NoCoin);
    };
    let offering: Vec<Offering> = (wallet.hubs()?.into_iter())
        .filter_map(|(url, info)| Some((url, info.contracts?.range)))
        .filter(|(_, range)| check_range(range).is_ok())
        .collect();
    if offering.is_empty() {
        return not(NoOffer::NoHub);
    }
    // Whether a hub has one of hers, and whether that one is closing.
    let busy_at = |url: &str| {
        let url = url.trim_end_matches('/');
        busy.iter()
            .find(|(hub, _)| *hub == url)
            .map(|&(_, closing)| closing)
    };
    let (free, taken): (Vec<Offering>, Vec<Offering>) =
        (offering.into_iter()).partition(|(url, _)| busy_at(url).is_none());
    if let ([], [(hub, _), ..]) = (free.as_slice(), taken.as_slice()) {
        let closing = busy_at(hub).unwrap_or(false);
        let hub = hub.clone();
        return not(NoOffer::Busy { hub, closing });
    }
    let ranked = match best(&free, coin) {
        Ok(ranked) => ranked,
        Err(why) => return not(why),
    };
    let mut short = false;
    for hub in &ranked {
        match quoted(wallet, tip, hub).await {
            Ok(Some(quote)) => return Ok(ContractOffer::Quoted { quote }),
            Ok(None) => short = true,
            Err(e) => tracing::info!(hub, "no contract offered there now: {e}"),
        }
    }
    if short {
        return not(NoOffer::TooShort);
    }
    let hub = ranked.first().map_or_else(String::new, |h| (*h).to_owned());
    not(NoOffer::Unanswered { hub })
}

/// `all`, each with what it protects of the notes held now, `tip` being
/// the chain's height.
pub fn listed<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    all: &[holder::Contract],
) -> Result<Vec<Contract>, LicashError> {
    let covers = holder::coverage(wallet, wallet.path(), all, tip).map_err(failed)?;
    let covered = |c: &holder::Contract| covers.get(&c.id).copied().unwrap_or(0);
    let reserves = holder::reserves(wallet.path(), all).map_err(failed)?;
    Ok(all
        .iter()
        .map(|c| contract_record(wallet, tip, c, covered(c), reserves.get(&c.id).copied()))
        .collect())
}

/// Of `balance`, what contracts protect and what contracts hold on Bitcoin,
/// `tip` being the chain's height: its `covered_msat`, `opening` and
/// `reserved`. `reserved` are the coins of the wallet's that pending
/// transactions spend, by those transactions' ids, with their values.
/// Shared with the browser's wallet.
pub fn contracted_balance<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    balance: &mut Balance,
    reserved: &[(Txid, u64)],
) -> Result<(), LicashError> {
    let all = holder::list(wallet.path()).map_err(failed)?;
    if !all.is_empty() {
        let covered = holder::coverage(wallet, wallet.path(), &all, tip).map_err(failed)?;
        contracted(balance, &all, covered.values().sum(), tip, reserved);
        let spent_in_block =
            |coin: &OutPoint| wallet.silent_spent_at(coin).ok().flatten().is_some();
        let paying = paying_fundings(&all, reserved, spent_in_block);
        balance.reserved = holder::reserved(wallet.path(), &all, tip, &paying).map_err(failed)?;
        let folds = holder::fold_returns(wallet.path(), &all).map_err(failed)?;
        balance.returning = returning(&folds, |txid| wallet.silent_saw(txid).unwrap_or(true));
    }
    Ok(())
}

/// What `folds`, each a fold's txid with what it pays her wallet, still owe
/// it: those of which `seen` finds no coin of hers, as a scan has not found
/// them. A fold seen is in her coins, so it is no more counted here, whether
/// it was spent since or not.
fn returning(folds: &[(Txid, u64)], seen: impl Fn(&Txid) -> bool) -> u64 {
    let unseen = folds.iter().filter(|(txid, _)| !seen(txid));
    unseen.map(|(_, sat)| sat).sum()
}

/// `c` as the apps show it at `tip`, with what it `covers` of the notes
/// held and the `reserve` of hers it holds.
pub fn contract_record<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    c: &holder::Contract,
    covers: u64,
    reserve: Option<u64>,
) -> Contract {
    let state = state(c, tip);
    let renew_by = renew_by(wallet, tip, c, &state);
    let step = match state {
        ContractState::Opening => Some(match (c.phase, holder::stepping(&c.id)) {
            // Its terms got: working out what it commits to on them.
            (Phase::Started, Some(took)) => preparing(took.as_secs(), holder::garbled(&c.id)),
            (phase, _) => opening_step(phase),
        }),
        ContractState::Confirming => {
            // As deep as the wallet saw her coin's spend: F, which
            // spends it.
            let spent_at = wallet.silent_spent_at(&c.deposit).ok().flatten();
            let confirmations = confirmations(spent_at, tip);
            Some(OpeningStep::Confirming { confirmations })
        }
        _ => None,
    };
    let transfer = (matches!(state, ContractState::Opening))
        .then(|| holder::traffic(&c.id))
        .flatten()
        .map(|t| Transfer {
            bytes: t.bytes,
            seconds: t.since.elapsed().as_secs(),
            // As a hub keeps on signet or mainnet, until it builds one.
            expected: t.expected.unwrap_or(upload(10)).max(t.bytes),
            expected_known: t.expected.is_some(),
        });
    let eta = step.map(opening_stage).map(|stage| {
        let block_seconds = u64::from(wallet.network().block_seconds());
        holder::eta(&c.id, c.created_at, stage, block_seconds, upload(10))
    });
    Contract {
        id: hex(&c.id),
        hub: c.hub.clone(),
        state,
        step,
        transfer,
        seconds_left: eta.map_or(0, |e| e.seconds_left),
        progress: eta.map_or(0, |e| e.permille),
        overdue: eta.is_some_and(|e| e.overdue),
        mock: c.mock,
        cap: u64::from(c.cap),
        covers_msat: crate::onchain_msat(covers),
        price: c.price,
        reserve,
        funded: c.funded,
        funded_received: c.funded_received,
        paid_from: c.value,
        protects_until: c.assert_height,
        renew_by,
        closes_at: c.close_height,
        funding: c.funding.map(|t| t.to_string()),
        created_at: c.created_at,
    }
}

/// The last block a lock of its hub's full length is allowed for `c`
/// ([`holder::exit::renew_by`]): from the next payments there can be
/// refused. None (0) unless it protects, or its terms are not read.
fn renew_by<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    c: &holder::Contract,
    state: &ContractState,
) -> u32 {
    if *state != ContractState::Protecting {
        return 0;
    }
    let margin = lock_margin(wallet);
    let safety = holder::safety::of(
        wallet,
        wallet.path(),
        &c.id,
        tip,
        margin,
        holder::exit::TIMEOUT_SLACK,
    );
    match safety {
        Ok(s) => holder::exit::renew_by(&s, lock_blocks(wallet, &c.hub)),
        Err(e) => {
            tracing::warn!(id = %hex(&c.id), "no renew-by block to tell: {e:#}");
            0
        }
    }
}

/// Of `coins`, the one to hold back for a forced close's fees while a
/// contract `running`: the smallest of [`FEE_COIN`] at least.
fn fee_coin(
    coins: &[licash_wallet::SilentCoin],
    running: bool,
) -> Option<&licash_wallet::SilentCoin> {
    let large = coins.iter().filter(|c| c.value >= FEE_COIN);
    large.min_by_key(|c| c.value).filter(|_| running)
}

/// Refuse malformed advertised ranges before choosing or pricing terms.
fn check_range(range: &licash_api::ContractRange) -> Result<(), LicashError> {
    if range.min_blocks > range.max_blocks || range.min_cap > range.max_cap {
        return Err(LicashError::invalid(
            "the hub offers an inverted contract range",
        ));
    }
    Ok(())
}

/// What a contract chosen within the checked `range` is at first: the
/// one `coin` funds whole but for what the hub adds to make a cap
/// ([`absorbing`]), so that the hub funds as little as it can, over
/// half a year of its network's blocks, within the advertised bounds. A
/// coin too large for any: the largest it may have; none, or too small:
/// the least.
fn suggested(range: &licash_api::ContractRange, coin: Option<u64>) -> (u32, u32) {
    let blocks = range.suggested_blocks();
    let cap = match coin {
        Some(coin) => match absorbing(range, blocks, coin) {
            Some(fitted) => fitted.cap,
            None => range.max_cap_for(coin).unwrap_or(range.min_cap),
        },
        None => range.min_cap,
    };
    (cap, blocks)
}

/// The contract within `range` over `blocks` that a coin of `coin` sat
/// pays for and funds the rest of whole, asking no inbound ([`holder::fit`]),
/// before its hub is asked, and the dust of a taproot output.
fn absorbing(range: &licash_api::ContractRange, blocks: u32, coin: u64) -> Option<holder::Fit> {
    holder::fit(
        &holder::Pricing { range, lends: None },
        blocks,
        coin,
        330,
        range.min_cap,
        0,
    )
}

/// The hubs of `contracts`, by URL, to offer no contract at, at `tip`:
/// those with one being opened or protecting, and those with one forced
/// closed whose recovery is not among `over` (read as over), as its fees
/// may still need her coins there; each with whether it is for that,
/// closing. A recovery not read is not over.
fn busy<'a>(
    contracts: &'a [holder::Contract],
    tip: u32,
    over: &HashSet<[u8; 32]>,
) -> Vec<(&'a str, bool)> {
    contracts
        .iter()
        .filter_map(|c| {
            let running = matches!(
                state(c, tip),
                ContractState::Opening | ContractState::Confirming | ContractState::Protecting
            );
            let closing = c.forced && !over.contains(&c.id);
            (running || closing).then(|| (c.hub.trim_end_matches('/'), closing))
        })
        .collect()
}

/// A hub letting the wallet choose terms: its URL and its range.
type Offering = (String, licash_api::ContractRange);

/// Of `hubs`, those to offer a contract at, paid from a `coin` of so many
/// sat, of the suggested terms ([`suggested`]), the coin spent whole in
/// it: the one protecting the most first, then the cheapest. None that
/// takes no contract of the coin, or whose cost is more than is sane of it
/// ([`holder::fees::costly`]: her reserve, which comes back, is no cost).
/// If none is left, why, of them all: too costly at one, else too large
/// or of change none absorbs at one, else too little everywhere.
fn best(hubs: &[Offering], coin: u64) -> Result<Vec<&str>, NoOffer> {
    let mut offers: Vec<(&str, u32, u64)> = Vec::new();
    let (mut costly, mut unfit) = (false, false);
    for (hub, range) in hubs {
        let (_, blocks) = suggested(range, None);
        let Some(fitted) = absorbing(range, blocks, coin) else {
            unfit |= !too_little(range, blocks, coin);
            continue;
        };
        let price = range.price(fitted.cap, blocks, fitted.funded);
        if holder::fees::costly(price, range.reserve, coin).is_some() {
            costly = true;
            continue;
        }
        offers.push((hub.as_str(), fitted.cap, price));
    }
    offers.sort_by_key(|&(_, cap, price)| (std::cmp::Reverse(cap), price));
    match offers.is_empty() {
        false => Ok(offers.into_iter().map(|(hub, ..)| hub).collect()),
        true if costly => Err(NoOffer::Costly),
        true if unfit => Err(NoOffer::NoFit),
        true => Err(NoOffer::TooLittle),
    }
}

/// Whether a coin of `coin` sat is below what the least contract within
/// `range` over `blocks` costs with a sat of hers in it: the first thing
/// [`holder::fit`] asks of a coin.
fn too_little(range: &licash_api::ContractRange, blocks: u32, coin: u64) -> bool {
    let least = range.cap_at_least(u64::from(range.min_cap));
    least.is_none_or(|cap| coin < 1 + range.price(cap, blocks, 1))
}

/// Of `balance`, the precisely claimable `covered` sat, and what contracts
/// being opened hold of the coins `reserved`
/// for transactions, by their ids: its `covered`, and its `opening` rather
/// than `moving`. `tip` is the chain's height.
///
/// Her coin that pays for a contract's funding F, `value` sat, is, once F
/// is signed, `price` (her reserve, held and counted in `reserved`, and the
/// hub's fee, spent) and the rest, `value - price`: her change, and the
/// `funded` part of hers that goes into the contract. While F waits in the
/// mempool that rest is `opening`. Once F is in a block the coin leaves the
/// wallet's coins, her change comes back as a coin of its own, and the
/// funded part is nowhere until the hub issues it as notes, once F is
/// buried: it stays in `opening` until then, so each sat is counted once
/// from the mempool to the notes, which are then in her balance as any.
fn contracted(
    balance: &mut Balance,
    contracts: &[holder::Contract],
    covered: u64,
    tip: u32,
    reserved: &[(Txid, u64)],
) {
    balance.covered_msat += crate::onchain_msat(covered);
    for c in contracts.iter().filter(|c| c.abandoned.is_none()) {
        let Some(funding) = c.funding else { continue };
        let mut paying = false;
        for (_, value) in reserved.iter().filter(|(by, _)| *by == funding) {
            paying = true;
            // Its price paid once signed: the rest is her part, issued back.
            balance.moving = balance.moving.saturating_sub(*value);
            balance.opening += value.saturating_sub(c.price);
        }
        if !paying && owes_funded_notes(c, tip) {
            balance.opening += c.funded;
        }
    }
}

/// The fundings of `contracts` whose price has left her wallet, short of
/// buried ones, which their fate tells: those her wallet's spends in no block
/// yet are (`reserved`), and those whose coin `spent_in_block` finds spent in
/// a block, which the wallet lists no more. Her reserve is held from either
/// ([`holder::reserved`]), so that her balance's total does not fall while F
/// waits in a block, nor rise once it is buried.
fn paying_fundings(
    contracts: &[holder::Contract],
    reserved: &[(Txid, u64)],
    spent_in_block: impl Fn(&OutPoint) -> bool,
) -> Vec<Txid> {
    let mut paying: Vec<Txid> = reserved.iter().map(|(by, _)| *by).collect();
    for c in contracts.iter().filter(|c| c.abandoned.is_none()) {
        let Some(funding) = c.funding else { continue };
        if c.fate != Some(Fate::Live) && !paying.contains(&funding) && spent_in_block(&c.deposit) {
            paying.push(funding);
        }
    }
    paying
}

/// Whether the hub is yet to issue `c`'s funded notes, which her recovery
/// would claim: F seen in a block, her part funded, not received, and the
/// contract neither over nor forced closed, nor past its assertion deadline.
fn owes_funded_notes(c: &holder::Contract, tip: u32) -> bool {
    c.funded > 0
        && !c.funded_received
        && matches!(c.fate, Some(Fate::Open | Fate::Live))
        && tip < c.assert_height
        && !c.over(tip)
        && !c.forced
}

/// The transactions of `contracts` that paid the wallet back, each with
/// its contract's hub: a fold, or those of a forced close, `recovered` by
/// contract id.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn returned(
    contracts: &[holder::Contract],
    recovered: &[([u8; 32], Vec<Txid>)],
) -> HashMap<Txid, String> {
    let mut by: HashMap<Txid, String> = contracts
        .iter()
        .filter_map(|c| c.folded.map(|txid| (txid, c.hub.clone())))
        .collect();
    for (id, txids) in recovered {
        let Some(c) = contracts.iter().find(|c| &c.id == id) else {
            continue;
        };
        by.extend(txids.iter().map(|txid| (*txid, c.hub.clone())));
    }
    by
}

/// What the contracts hold of her money besides her coins and notes, for
/// the balance's past to count ([`held`]); `tip` is the chain's height and
/// `time_of` tells the time of the block at a height.
pub fn held_in_contracts<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    time_of: &dyn Fn(u32) -> Option<i64>,
) -> Result<Vec<Held>, LicashError> {
    let all = holder::list(wallet.path()).map_err(failed)?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let reserves = holder::reserves(wallet.path(), &all).map_err(failed)?;
    let receipts: Vec<Activity> = (wallet.receipts()?.iter())
        .map(|r| crate::history::received_activity(r, None))
        .collect();
    // The transactions that paid her back as a contract closed, with
    // the block each is in.
    let recovered = holder::recovery::recoveries(wallet.path()).map_err(failed)?;
    let journal = wallet.journal()?;
    let returned_at = |c: &holder::Contract| {
        let by_recovery = recovered.iter().filter(|r| r.id == c.id);
        let by_recovery = by_recovery.flat_map(|r| [r.fold, r.payout, r.sweep]);
        let paid: Vec<Txid> = c.folded.into_iter().chain(by_recovery.flatten()).collect();
        let coins = journal.coins.iter().filter(|j| paid.contains(&j.txid));
        coins.filter_map(|j| time_of(j.height)).min()
    };
    Ok(held(&all, tip, &reserves, receipts, &returned_at, time_of))
}

/// Each contract's cap and cost, in sat, by its id.
pub type CapsAndCosts = HashMap<String, (u64, u64)>;

/// What the contracts count for the statistics: each one's cap and cost, in
/// sat, by its id, and the transactions funding those signed; `tip` is the
/// chain's height.
pub fn stats_of_contracts<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
) -> Result<(CapsAndCosts, Vec<Txid>), LicashError> {
    let all = holder::list(wallet.path()).map_err(failed)?;
    let by_id = listed(wallet, tip, &all)?
        .iter()
        .map(|c| (c.id.clone(), (c.cap, cost(c.price, c.reserve))))
        .collect();
    Ok((by_id, all.iter().filter_map(|c| c.funding).collect()))
}

/// What `contracts` hold of her money at `tip` that is neither a coin nor
/// a note, for the balance's past to count as the balance counts it now:
/// her reserve in each (`reserves`, by id) until it is over, and her funded
/// part until the hub's notes of it came (the earliest of `receipts`, her
/// receipts as lines, as [`issued_receipts`] picks it) or, if they are
/// not to come, until it ends. Each carries its price and when it started,
/// from which the price is gone from the balance's past. `returned_at` tells
/// when a contract paid her back on Bitcoin as it closed; `time_of` the time
/// of the block at a height.
fn held(
    contracts: &[holder::Contract],
    tip: u32,
    reserves: &HashMap<[u8; 32], u64>,
    mut receipts: Vec<Activity>,
    returned_at: &dyn Fn(&holder::Contract) -> Option<i64>,
    time_of: &dyn Fn(u32) -> Option<i64>,
) -> Vec<Held> {
    let mut held = Vec::new();
    // The oldest first, as each takes the earliest receipt of its amount.
    let mut signed: Vec<&holder::Contract> = (contracts.iter())
        .filter(|c| c.funding.is_some() && c.abandoned.is_none() && c.fate != Some(Fate::Dead))
        .collect();
    signed.sort_by_key(|c| c.created_at);
    for c in signed {
        let ended = returned_at(c).or_else(|| {
            let over = c.over(tip) || c.forced;
            over.then(|| time_of(c.close_height)).flatten()
        });
        let funded_until = if c.funded_received {
            let one = [(c.hub.as_str(), c.funded, c.created_at)];
            let taken = issued_receipts(&receipts, one);
            let at = receipts
                .iter()
                .find(|a| taken.contains(&a.id))
                .and_then(|a| a.at);
            receipts.retain(|a| !taken.contains(&a.id));
            // Unknown when they came: not held at all.
            Some(at.unwrap_or(0))
        } else if owes_funded_notes(c, tip) {
            None
        } else {
            Some(ended.unwrap_or(0))
        };
        held.push(Held {
            id: c.id,
            coin: (c.deposit.txid, c.value),
            price: c.price,
            signed_at: c.created_at,
            reserve: reserves.get(&c.id).copied().unwrap_or(0),
            reserve_until: ended,
            funded: c.funded,
            funded_until,
        });
    }
    held
}

/// The coins that paid for the fundings of `contracts`, with their values:
/// of those signed, not given up, nor with a funding that can never
/// confirm (whose coin was spent otherwise, and has its own line).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn deposit_coins(contracts: &[holder::Contract]) -> Vec<(OutPoint, u64)> {
    let paid = contracts
        .iter()
        .filter(|c| c.funding.is_some() && c.abandoned.is_none() && c.fate != Some(Fate::Dead));
    paid.map(|c| (c.deposit, c.value)).collect()
}

fn hex(id: &[u8; 32]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

/// Why a contract whose funding can never confirm failed.
const DEAD: &str = "its funding can never confirm: its coin was spent otherwise";

/// `c` as a line of the history from the start of its opening: under way
/// while opened, then until its funding is in a block, when it has paid
/// its price; failed if given up short of signing it, saying why, or if
/// its funding can never confirm. Its amount is what it cost: its price
/// less her `reserve`, which stays hers; all of it if the reserve is not
/// known.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn activity(c: &holder::Contract, reserve: Option<u64>) -> Activity {
    let state = match (&c.abandoned, c.fate) {
        (Some(_), _) | (None, Some(Fate::Dead)) => State::Failed,
        (None, Some(Fate::Live)) if c.phase == Phase::Funded => State::Done,
        _ => State::Pending,
    };
    let detail = match (&c.abandoned, state) {
        (Some(why), _) => why.clone(),
        (None, State::Failed) => DEAD.into(),
        _ => c.hub.clone(),
    };
    Activity {
        id: hex(&c.id),
        kind: Kind::Contract,
        state,
        amount_msat: crate::onchain_msat(cost(c.price, reserve)),
        fee_msat: 0,
        detail,
        at: Some(c.created_at),
        memo: None,
        from: None,
        code: None,
        to: None,
    }
}

/// What a contract of `price` costs, in sat: its price less her `reserve`,
/// which is hers still. All of it if the reserve is not known.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn cost(price: u64, reserve: Option<u64>) -> u64 {
    price - reserve.unwrap_or(0).min(price)
}

/// Where an opening at `step` is, for its time left.
fn opening_stage(step: OpeningStep) -> holder::Stage {
    match step {
        OpeningStep::Terms | OpeningStep::Preparing { .. } | OpeningStep::Choosing => {
            holder::Stage::Early
        }
        OpeningStep::Uploading => holder::Stage::Uploading,
        OpeningStep::Signatures | OpeningStep::Signing => holder::Stage::Late,
        OpeningStep::Confirming { confirmations } => holder::Stage::Confirming { confirmations },
    }
}

/// What an opening at `phase` waits on: what follows the last step done.
/// The wallet preparing a contract for `seconds`, `garbled` instances of
/// how many being built so far ([`holder::garbled`]).
fn preparing(seconds: u64, garbled: Option<(u32, u32)>) -> OpeningStep {
    let (done, total) = garbled.unwrap_or((0, 0));
    OpeningStep::Preparing {
        seconds,
        done,
        total,
    }
}

fn opening_step(phase: Phase) -> OpeningStep {
    match phase {
        Phase::Started => OpeningStep::Terms,
        Phase::Committed => OpeningStep::Choosing,
        Phase::Chosen => OpeningStep::Uploading,
        Phase::Consented => OpeningStep::Signatures,
        Phase::Signing => OpeningStep::Signing,
        Phase::Funded => OpeningStep::Confirming { confirmations: 0 },
    }
}

/// How deep a transaction in block `at`, if any, is at `tip`: 1 in the
/// tip, and at least 1 in a block the wallet saw, its tip behind.
fn confirmations(at: Option<u32>, tip: u32) -> u32 {
    at.map_or(0, |at| tip.saturating_sub(at) + 1)
}

/// Why a contract opened under RISC Zero, not yet closed, protects nothing
/// in this app.
const RISC_ZERO: &str = "opened under RISC Zero, which this release does not recover: \
                         recover it with the release before";

/// Where `c` stands at `tip`.
fn state(c: &holder::Contract, tip: u32) -> ContractState {
    if let Some(reason) = &c.abandoned {
        return ContractState::Failed {
            reason: reason.clone(),
        };
    }
    if c.folded.is_some() {
        return ContractState::Closed;
    }
    if c.risc_zero && !(c.fate == Some(Fate::Live) && tip >= c.close_height) {
        return ContractState::Failed {
            reason: RISC_ZERO.into(),
        };
    }
    // Forced closed past giving up: its recovery, not it, carries on.
    if c.forced {
        return ContractState::Closed;
    }
    match c.fate {
        Some(Fate::Dead) => ContractState::Failed {
            reason: DEAD.into(),
        },
        Some(Fate::Live) if tip >= c.close_height => ContractState::Closed,
        Some(Fate::Live) if tip >= c.assert_height => ContractState::Ending,
        Some(Fate::Live) => ContractState::Protecting,
        _ if c.phase < Phase::Funded => ContractState::Opening,
        _ => ContractState::Confirming,
    }
}

/// What a contract paid for with notes costs ([`Wallet::paid_contract_quote`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct PaidContractQuote {
    pub hub: String,
    pub blocks: u32,
    /// The least cap asked, if any.
    pub least: Option<u64>,
    /// What the coin is worth: the price and the wallet's part.
    pub value: u64,
    /// The hub's fee, interest and reserve.
    pub price: u64,
    pub cap: u64,
    /// The wallet's part of the contract.
    pub funded: u64,
    /// The coin's payout to the wallet's own address: what it costs on top
    /// of its value, and through whom.
    pub payout: PayoutQuote,
}

/// A contract paid for with notes ([`Wallet::open_paid_contract`]): its
/// coin's payout, by its ticket, and the contract it opens once the wallet
/// found the coin.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct PaidContract {
    /// The payout's ticket: its hash among the payouts.
    pub ticket: String,
    pub hub: String,
    /// What the coin is worth.
    pub value: u64,
}

pub fn unavailable(e: anyhow::Error) -> LicashError {
    LicashError::from_any(e, |reason| LicashError::Unavailable { reason })
}

pub fn failed(e: anyhow::Error) -> LicashError {
    LicashError::from_any(e, |reason| LicashError::Failed { reason })
}

#[cfg(test)]
mod tests {
    use bitcoin::hashes::Hash as _;

    use super::*;

    const HUB: &str = "https://hub.example";

    fn contract(id: u8, phase: Phase, fate: Option<Fate>) -> holder::Contract {
        holder::Contract {
            id: [id; 32],
            hub: HUB.into(),
            phase,
            mock: true,
            deposit: OutPoint::null(),
            value: 60_000,
            price: 23_000,
            cap: 4_096,
            assert_height: 360,
            close_height: 500,
            since: 200,
            funding: (phase == Phase::Funded).then(|| Txid::from_byte_array([id; 32])),
            fate,
            abandoned: None,
            created_at: 0,
            folded: None,
            funded: 0,
            funded_received: false,
            risc_zero: false,
            forced: false,
        }
    }

    #[test]
    fn contracts_stand_as_their_phase_fate_and_the_chain_say() {
        let live = contract(1, Phase::Funded, Some(Fate::Live));
        assert_eq!(state(&live, 359), ContractState::Protecting);
        assert_eq!(state(&live, 360), ContractState::Ending);
        assert_eq!(state(&live, 500), ContractState::Closed);
        let state_of = |phase, fate| state(&contract(2, phase, fate), 300);
        assert_eq!(state_of(Phase::Consented, None), ContractState::Opening);
        assert_eq!(state_of(Phase::Funded, None), ContractState::Confirming);
        assert_eq!(
            state_of(Phase::Funded, Some(Fate::Open)),
            ContractState::Confirming
        );
        let dead = state_of(Phase::Funded, Some(Fate::Dead));
        assert!(matches!(dead, ContractState::Failed { .. }), "{dead:?}");
        let mut refused = contract(3, Phase::Committed, None);
        refused.abandoned = Some("refused".into());
        let reason = "refused".to_owned();
        assert_eq!(state(&refused, 300), ContractState::Failed { reason });
        // Opened under RISC Zero: protecting nothing here until it closes.
        let mut old = contract(4, Phase::Funded, Some(Fate::Live));
        old.risc_zero = true;
        let reason = RISC_ZERO.to_owned();
        assert_eq!(state(&old, 359), ContractState::Failed { reason });
        assert_eq!(state(&old, 500), ContractState::Closed);
    }

    #[test]
    fn the_coin_held_back_for_fees_is_the_smallest_large_enough_while_a_contract_runs() {
        let coin = |n: u8, value| licash_wallet::SilentCoin {
            outpoint: OutPoint::new(Txid::from_byte_array([n; 32]), 0),
            value,
            height: 100,
            change: false,
            spending: None,
        };
        let coins = [
            coin(1, 500_000),
            coin(2, 99_999),
            coin(3, 100_000),
            coin(4, 250_000),
        ];
        let held = fee_coin(&coins, true).map(|c| c.value);
        assert_eq!(held, Some(100_000));
        // None runs: none held back.
        assert!(fee_coin(&coins, false).is_none());
        // None large enough: none, best effort.
        assert!(fee_coin(&coins[1..2], true).is_none());
    }

    #[test]
    fn a_contract_forced_closed_past_giving_up_protects_nothing_again() {
        let mut forced = contract(1, Phase::Funded, Some(Fate::Live));
        forced.forced = true;
        // Before its assertion, past it, and past its close: ended.
        assert_eq!(state(&forced, 359), ContractState::Closed);
        assert_eq!(state(&forced, 360), ContractState::Closed);
        assert_eq!(state(&forced, 500), ContractState::Closed);
        // Opened under RISC Zero: failed, as before, until its close.
        forced.risc_zero = true;
        let reason = RISC_ZERO.to_owned();
        assert_eq!(state(&forced, 359), ContractState::Failed { reason });
        // Given up or folded: as it says.
        let mut given_up = contract(2, Phase::Committed, None);
        given_up.abandoned = Some("refused".into());
        given_up.forced = true;
        let reason = "refused".to_owned();
        assert_eq!(state(&given_up, 300), ContractState::Failed { reason });
    }

    #[test]
    fn no_contract_is_offered_at_a_hub_while_one_there_runs_or_its_forced_close_does() {
        let other = |id, fate| holder::Contract {
            hub: "https://other.example/".into(),
            ..contract(id, Phase::Funded, fate)
        };
        // Protecting at one, ended at the other: the first busy.
        let all = [
            contract(1, Phase::Funded, Some(Fate::Live)),
            other(2, Some(Fate::Dead)),
        ];
        assert_eq!(busy(&all, 300, &HashSet::new()), [(HUB, false)]);
        // Forced closed, its recovery under way, or not read: busy, closing.
        let mut forced = other(3, Some(Fate::Live));
        forced.forced = true;
        let all = [forced];
        assert_eq!(
            busy(&all, 300, &HashSet::new()),
            [("https://other.example", true)]
        );
        // Its recovery over: free, as are others'.
        assert!(busy(&all, 300, &HashSet::from([[3; 32]])).is_empty());
        // Being opened, and confirming: busy.
        let all = [contract(4, Phase::Consented, None), other(5, None)];
        assert_eq!(
            busy(&all, 300, &HashSet::new()),
            [(HUB, false), ("https://other.example", false)]
        );
    }

    /// A hub's range as Mutinynet's hub announced it: a least cap of
    /// 131,071 sat, a 25,000 sat reserve and a 10,000 sat fee.
    fn mutinynet() -> licash_api::ContractRange {
        licash_api::ContractRange {
            min_cap: 131_071,
            max_cap: 33_554_431,
            min_blocks: 4_032,
            max_blocks: 100_000,
            per_coin: u32::MAX,
            reserve: 25_000,
            fee: 10_000,
            ppm_year: 3_000,
            ppm_year_funded: 0,
            year_blocks: 1_051_200,
            own_setup_fee: None,
            own_setup_bls12_381: false,
        }
    }

    #[test]
    fn a_coin_offered_no_contract_says_why_of_all_the_hubs() {
        let hubs = [(HUB.to_owned(), mutinynet())];
        // Of a hundred thousand sat: a contract at the hub, the hub lending the rest of its cap.
        assert_eq!(best(&hubs, 105_898), Ok(vec![HUB]));
        // Below its reserve and fee: too little.
        assert_eq!(best(&hubs, 30_000), Err(NoOffer::TooLittle));
        // A small reserve: its fee and interest more than half the coin, too costly.
        let small_reserve = licash_api::ContractRange {
            reserve: 1_000,
            ..mutinynet()
        };
        let costly = [("https://other.example".to_owned(), small_reserve)];
        assert_eq!(best(&costly, 15_000), Err(NoOffer::Costly));
        // Too costly at one hub and too little at another: too costly, which a larger coin mends.
        let both = [hubs[0].clone(), costly[0].clone()];
        assert_eq!(best(&both, 15_000), Err(NoOffer::Costly));
        // Beyond what the hub lends and its largest cap: no fit.
        let small = licash_api::ContractRange {
            max_cap: 131_071,
            ..mutinynet()
        };
        let hubs = [(HUB.to_owned(), small)];
        assert_eq!(best(&hubs, 10_000_000), Err(NoOffer::NoFit));
    }

    #[test]
    fn a_quote_marks_the_coins_home_would_call_costly() {
        let coin = |n: u8, value| licash_wallet::SilentCoin {
            outpoint: OutPoint::new(Txid::from_byte_array([n; 32]), 0),
            value,
            height: 100,
            change: false,
            spending: None,
        };
        let coins = [coin(1, 105_898), coin(2, 15_000), coin(3, 12_000)];
        let blocks = mutinynet().suggested_blocks();
        let small_reserve = licash_api::ContractRange {
            reserve: 1_000,
            ..mutinynet()
        };
        let costly = costly_coins(&small_reserve, blocks, &coins);
        let at = |n: usize| coins[n].outpoint.to_string();
        assert!(!costly.contains(&at(0)));
        assert!(costly.contains(&at(1)));
        for c in &coins {
            let hubs = [("https://other.example".to_owned(), small_reserve)];
            let home = best(&hubs, c.value) == Err(NoOffer::Costly);
            assert_eq!(
                costly.contains(&c.outpoint.to_string()),
                home,
                "{}",
                c.value
            );
        }
        assert!(costly_coins(&mutinynet(), blocks, &coins[..1]).is_empty());
    }

    #[test]
    fn an_opening_waits_on_what_follows_its_last_step() {
        use OpeningStep::*;
        let steps = Phase::ALL.map(opening_step);
        let confirming = Confirming { confirmations: 0 };
        assert_eq!(
            steps,
            [Terms, Choosing, Uploading, Signatures, Signing, confirming]
        );
        // Its funding in no block yet, in the tip, deeper.
        assert_eq!(confirmations(None, 300), 0);
        assert_eq!(confirmations(Some(300), 300), 1);
        assert_eq!(confirmations(Some(298), 300), 3);
        assert_eq!(confirmations(Some(301), 300), 1);
    }

    /// Every step of an opening has a place in its time left, the ones before
    /// the upload alike.
    #[test]
    fn each_opening_step_has_a_stage_of_its_time_left() {
        use holder::Stage::*;
        let steps = [
            (OpeningStep::Terms, Early),
            (preparing(3, None), Early),
            (OpeningStep::Choosing, Early),
            (OpeningStep::Uploading, Uploading),
            (OpeningStep::Signatures, Late),
            (OpeningStep::Signing, Late),
            (
                OpeningStep::Confirming { confirmations: 2 },
                Confirming { confirmations: 2 },
            ),
        ];
        for (step, stage) in steps {
            assert_eq!(opening_stage(step), stage);
        }
    }

    /// How far the preparation has come reaches the apps as two numbers,
    /// 0 of 0 while it is not counting, and a record without them (as
    /// an earlier build wrote it) reads as that.
    #[test]
    fn a_preparation_says_how_many_instances_are_garbled_of_how_many() {
        assert_eq!(
            serde_json::to_value(preparing(12, Some((3, 78)))).unwrap(),
            serde_json::json!({"type": "preparing", "seconds": 12, "done": 3, "total": 78})
        );
        let none = serde_json::to_value(preparing(5, None)).unwrap();
        assert_eq!(
            (none["done"].as_u64(), none["total"].as_u64()),
            (Some(0), Some(0))
        );
        let old: OpeningStep =
            serde_json::from_value(serde_json::json!({"type": "preparing", "seconds": 7})).unwrap();
        assert_eq!(old, preparing(7, None));
    }

    #[test]
    fn what_a_contract_paid_back_is_known_by_its_fold_or_forced_close() {
        let txid = |b: u8| Txid::from_byte_array([b; 32]);
        let mut folded = contract(1, Phase::Funded, Some(Fate::Live));
        folded.folded = Some(txid(10));
        let mut forced = contract(2, Phase::Funded, Some(Fate::Live));
        forced.hub = "https://other.example".into();
        let live = contract(3, Phase::Funded, Some(Fate::Live));
        let recovered = [
            ([2; 32], vec![txid(20), txid(21)]),
            // A recovery of no contract kept: nothing to say it was.
            ([9; 32], vec![txid(90)]),
        ];
        let by = returned(&[folded, forced, live], &recovered);
        assert_eq!(by.len(), 3, "{by:?}");
        assert_eq!(by[&txid(10)], HUB);
        assert_eq!(by[&txid(20)], "https://other.example");
        assert_eq!(by[&txid(21)], "https://other.example");
    }

    #[test]
    fn contracts_are_in_the_history_from_their_opening_done_once_confirmed() {
        // Being opened: under way, at its hub, from its start.
        let opening = activity(&contract(1, Phase::Consented, None), None);
        assert_eq!(
            (opening.kind, opening.state, opening.detail.as_str()),
            (Kind::Contract, State::Pending, HUB)
        );
        assert_eq!(
            opening.at,
            Some(contract(1, Phase::Started, None).created_at)
        );
        // Given up short of signing: failed, saying why.
        let mut refused = contract(2, Phase::Chosen, None);
        refused.abandoned = Some("refused".into());
        let refused = activity(&refused, None);
        assert_eq!(
            (refused.state, refused.detail.as_str()),
            (State::Failed, "refused")
        );
        // Not done before its funding is signed, whatever its fate says.
        let early = activity(&contract(4, Phase::Signing, Some(Fate::Live)), None);
        assert_eq!(early.state, State::Pending);
        let line = |fate| activity(&contract(3, Phase::Funded, fate), None);
        let confirming = line(None);
        assert_eq!(
            (confirming.kind, confirming.state, confirming.amount_msat),
            (Kind::Contract, State::Pending, 23_000_000)
        );
        assert_eq!(
            (confirming.id, confirming.detail),
            (hex(&[3; 32]), HUB.into())
        );
        assert_eq!(line(Some(Fate::Open)).state, State::Pending);
        assert_eq!(line(Some(Fate::Live)).state, State::Done);
        let dead = line(Some(Fate::Dead));
        assert_eq!((dead.state, dead.detail.as_str()), (State::Failed, DEAD));
    }

    #[test]
    fn balance_uses_claimable_coverage_instead_of_nominal_caps() {
        let contracts = [
            contract(1, Phase::Funded, Some(Fate::Live)),
            contract(2, Phase::Funded, Some(Fate::Live)),
            // Not yet, or no longer, protecting.
            contract(3, Phase::Funded, Some(Fate::Open)),
            contract(4, Phase::Consented, None),
        ];
        let covered = |claimable| {
            let mut balance = Balance::default();
            contracted(&mut balance, &contracts, claimable, 300, &[]);
            balance.covered_msat
        };
        assert_eq!(covered(68), 68_000);
        assert_eq!(covered(0), 0);
    }

    #[test]
    fn aggregate_coverage_preserves_opening_coin_accounting() {
        let ending = |id, assert_height| holder::Contract {
            assert_height,
            ..contract(id, Phase::Funded, Some(Fate::Live))
        };
        // The latest first by id, the earliest first by deadline.
        let contracts = [ending(1, 400), ending(2, 380), ending(3, 400)];
        let other = holder::Contract {
            hub: "https://other.example".into(),
            ..ending(4, 370)
        };
        let all = [&contracts[..], &[other]].concat();
        let mut balance = Balance {
            covered_msat: 2_000,
            ..Balance::default()
        };
        contracted(&mut balance, &all, 68, 300, &[]);
        assert_eq!(balance.covered_msat, 70_000);
        assert_eq!(balance.opening, 0);
    }

    #[test]
    fn genuine_claimable_coverage_is_not_gated_on_phone_proving() {
        let genuine = holder::Contract {
            mock: false,
            ..contract(1, Phase::Funded, Some(Fate::Live))
        };
        let mock = contract(2, Phase::Funded, Some(Fate::Live));
        let covered = |contracts: &[holder::Contract]| {
            let mut balance = Balance::default();
            contracted(&mut balance, contracts, 68, 300, &[]);
            balance.covered_msat
        };
        assert_eq!(covered(std::slice::from_ref(&genuine)), 68_000);
        assert_eq!(covered(&[genuine, mock]), 68_000);
    }

    /// A fold is returning until a scan finds a coin of it, then it is her coin
    /// and no more returning, spent since or not: each fold counted once.
    #[test]
    fn a_fold_is_returning_until_its_coin_is_seen_and_never_both() {
        let (a, b) = (
            Txid::from_byte_array([1; 32]),
            Txid::from_byte_array([2; 32]),
        );
        let folds = [(a, 25_000), (b, 7_000)];
        assert_eq!(returning(&[], |_| false), 0);
        assert_eq!(returning(&folds, |_| false), 32_000);
        assert_eq!(returning(&folds, |t| *t == a), 7_000);
        assert_eq!(returning(&folds, |_| true), 0);
    }

    #[test]
    fn a_coin_paying_for_a_contract_shows_as_its_change_to_come() {
        let signed = contract(1, Phase::Funded, None);
        let f = signed.funding.unwrap();
        let other = Txid::from_byte_array([9; 32]);
        let mut balance = Balance {
            moving: 60_000 + 10_000,
            ..Balance::default()
        };
        let reserved = [(f, 60_000), (other, 10_000)];
        contracted(&mut balance, &[signed], 0, 300, &reserved);
        assert_eq!((balance.moving, balance.opening), (10_000, 37_000));
    }

    /// What `contracted` makes of `balance` for `c` alone at `tip`, F being
    /// in the mempool when `pending`: its `moving` and `opening`.
    fn opening_of(c: holder::Contract, tip: u32, pending: bool) -> (u64, u64) {
        let reserved = [(c.funding.unwrap_or(Txid::all_zeros()), 60_000)];
        let mut balance = Balance {
            moving: if pending { 60_000 } else { 0 },
            ..Balance::default()
        };
        let seen: &[(Txid, u64)] = if pending { &reserved } else { &[] };
        contracted(&mut balance, &[c], 0, tip, seen);
        (balance.moving, balance.opening)
    }

    fn funding_some(fate: Option<Fate>) -> holder::Contract {
        holder::Contract {
            funded: 30_000,
            ..contract(1, Phase::Funded, fate)
        }
    }

    /// Each sat of her part is counted once: in `opening` with her change
    /// while F is in the mempool, alone from F's block until the hub's
    /// notes are received, then as notes only.
    #[test]
    fn a_contracts_funded_part_stays_in_the_balance_until_its_notes_arrive() {
        // In the mempool: her coin less the price, as before.
        let pending = funding_some(None);
        assert_eq!(opening_of(pending, 100, true), (0, 37_000));
        // In a block, not buried yet, or buried and the notes not issued:
        // her part alone, her change being a coin of its own.
        for fate in [Fate::Open, Fate::Live] {
            assert_eq!(
                opening_of(funding_some(Some(fate)), 100, false),
                (0, 30_000)
            );
        }
        // Received: they are notes now.
        let received = holder::Contract {
            funded_received: true,
            ..funding_some(Some(Fate::Live))
        };
        assert_eq!(opening_of(received, 100, false), (0, 0));
        // Funding none of it herself.
        let none = holder::Contract {
            funded: 0,
            ..funding_some(Some(Fate::Live))
        };
        assert_eq!(opening_of(none, 100, false), (0, 0));
        // Not signed: her coin is still hers on Bitcoin, nothing of it
        // is in the contract.
        let unsigned = holder::Contract {
            funding: None,
            ..funding_some(None)
        };
        assert_eq!(opening_of(unsigned, 100, false), (0, 0));
    }

    /// A contract that is not to claim its funded notes holds none of her
    /// balance: given up, F never confirming, closed early or forced closed,
    /// or past its assertion deadline or close.
    #[test]
    fn a_contract_not_to_claim_its_funded_notes_counts_none_of_them() {
        let live = || funding_some(Some(Fate::Live));
        let count = |c| opening_of(c, 100, false).1;
        assert_eq!(count(live()), 30_000);
        let abandoned = holder::Contract {
            abandoned: Some("refused".into()),
            ..live()
        };
        assert_eq!(count(abandoned), 0);
        assert_eq!(count(funding_some(Some(Fate::Dead))), 0);
        assert_eq!(count(funding_some(None)), 0);
        let folded = holder::Contract {
            folded: Some(Txid::from_byte_array([9; 32])),
            ..live()
        };
        assert_eq!(count(folded), 0);
        let forced = holder::Contract {
            forced: true,
            ..live()
        };
        assert_eq!(count(forced), 0);
        let (assert_height, close_height) = (live().assert_height, live().close_height);
        assert_eq!(opening_of(live(), assert_height - 1, false).1, 30_000);
        assert_eq!(opening_of(live(), assert_height, false).1, 0);
        assert_eq!(opening_of(live(), close_height, false).1, 0);
    }

    /// A contract as the owner of a 100,000 sat coin opened one: the hub's
    /// fee 10,000 and interest, her reserve 25,000, the rest of the coin hers.
    fn opened_from_a_coin(fate: Option<Fate>) -> holder::Contract {
        holder::Contract {
            deposit: OutPoint::new(Txid::from_byte_array([7; 32]), 0),
            value: 100_000,
            price: 35_489,
            funded: 64_511,
            ..contract(1, Phase::Funded, fate)
        }
    }

    /// What the contract's line says it cost: its price less her reserve,
    /// which is hers still, all of it where the reserve is not known.
    #[test]
    fn a_contracts_line_is_what_it_cost_without_her_reserve() {
        let c = opened_from_a_coin(Some(Fate::Live));
        assert_eq!(activity(&c, Some(25_000)).amount_msat, 10_489_000);
        assert_eq!(activity(&c, None).amount_msat, 35_489_000);
        // A reserve above the price is no negative cost.
        assert_eq!(activity(&c, Some(40_000)).amount_msat, 0);
        assert_eq!(cost(35_489, Some(25_000)), 10_489);
    }

    /// The total of her balance, in sat, as the apps add it up, with her
    /// reserve counted as `holds_reserve` says.
    fn total(c: &holder::Contract, tip: u32, pending: bool, spent_in_block: bool) -> u64 {
        let f = c.funding.unwrap();
        let reserved: Vec<(Txid, u64)> = if pending { vec![(f, 100_000)] } else { vec![] };
        let mut balance = Balance {
            moving: if pending { 100_000 } else { 0 },
            notes_msat: if c.funded_received {
                c.funded * 1_000
            } else {
                0
            },
            ..Balance::default()
        };
        contracted(&mut balance, std::slice::from_ref(c), 0, tip, &reserved);
        let paying = paying_fundings(std::slice::from_ref(c), &reserved, |_| spent_in_block);
        let held = holder::holds_reserve(c, tip, &HashSet::new(), &paying);
        let reserve = if held { 25_000 } else { 0 };
        balance.notes_msat / 1_000 + balance.onchain + balance.moving + balance.opening + reserve
    }

    /// The balance does not move while a contract opens (her coin's cost
    /// aside, paid once F is signed): 89,511 sat from F in the mempool, in a
    /// block and buried, until the notes of her part arrive.
    #[test]
    fn the_total_is_the_same_from_the_signing_of_a_contract_to_its_live_notes() {
        let tip = 100;
        // F in the mempool, her coin spent by it.
        assert_eq!(total(&opened_from_a_coin(None), tip, true, false), 89_511);
        assert_eq!(
            total(&opened_from_a_coin(Some(Fate::Open)), tip, true, false),
            89_511
        );
        // F in a block, not buried: the wallet lists her coin no more.
        let open = opened_from_a_coin(Some(Fate::Open));
        assert_eq!(total(&open, tip, false, true), 89_511);
        // Buried, her part not issued yet.
        let live = opened_from_a_coin(Some(Fate::Live));
        assert_eq!(total(&live, tip, false, true), 89_511);
        // Her part issued: notes, with the reserve.
        let received = holder::Contract {
            funded_received: true,
            ..live
        };
        assert_eq!(total(&received, tip, false, true), 89_511);
        // Without what finds F in a block, her reserve would be left out
        // until F is buried.
        assert_eq!(total(&open, tip, false, false), 64_511);
    }

    #[test]
    fn a_funding_in_a_block_is_paying_unless_buried_or_given_up() {
        let signed = opened_from_a_coin(Some(Fate::Open));
        let f = signed.funding.unwrap();
        let live = holder::Contract {
            fate: Some(Fate::Live),
            ..contract(2, Phase::Funded, Some(Fate::Live))
        };
        let given_up = holder::Contract {
            abandoned: Some("refused".into()),
            ..contract(3, Phase::Funded, None)
        };
        let all = [signed, live, given_up];
        assert!(paying_fundings(&all, &[], |_| false).is_empty());
        assert_eq!(paying_fundings(&all, &[], |_| true), vec![f]);
        // In the mempool too, once.
        assert_eq!(paying_fundings(&all, &[(f, 1)], |_| true), vec![f]);
    }

    #[test]
    fn the_coins_paying_for_fundings_are_those_of_contracts_signed_and_not_given_up() {
        let signed = opened_from_a_coin(Some(Fate::Live));
        let unsigned = contract(2, Phase::Consented, None);
        let dead = holder::Contract {
            fate: Some(Fate::Dead),
            ..contract(3, Phase::Funded, Some(Fate::Live))
        };
        let given_up = holder::Contract {
            abandoned: Some("refused".into()),
            ..contract(4, Phase::Funded, None)
        };
        let coins = deposit_coins(&[signed.clone(), unsigned, dead, given_up]);
        assert_eq!(coins, vec![(signed.deposit, 100_000)]);
    }

    /// Her reserve is held from the end of the coin until the contract is
    /// over, her funded part until the hub's notes of it came.
    #[test]
    fn a_contract_holds_her_reserve_and_funded_part_apart_from_coins_and_notes() {
        let c = holder::Contract {
            created_at: 100,
            funded_received: true,
            ..opened_from_a_coin(Some(Fate::Live))
        };
        let reserves = HashMap::from([(c.id, 25_000)]);
        let receipt = |id: &str, at| Activity {
            id: id.into(),
            kind: Kind::Received,
            state: State::Done,
            amount_msat: 64_511_000,
            fee_msat: 0,
            detail: HUB.into(),
            at: Some(at),
            memo: None,
            from: None,
            code: None,
            to: None,
        };
        let receipts = vec![
            receipt("later", 700),
            receipt("first", 500),
            receipt("old", 50),
        ];
        let never = |_: &holder::Contract| None;
        let times = |height: u32| Some(i64::from(height) * 10);
        let all = std::slice::from_ref(&c);
        let got = held(all, 100, &reserves, receipts.clone(), &never, &times);
        let coin = (c.deposit.txid, 100_000);
        let expected = Held {
            id: c.id,
            coin,
            price: 35_489,
            signed_at: 100,
            reserve: 25_000,
            reserve_until: None,
            funded: 64_511,
            funded_until: Some(500),
        };
        assert_eq!(got, vec![expected.clone()]);
        // Not yet issued: held until it is, which it is owed to be.
        let waiting = holder::Contract {
            funded_received: false,
            ..c.clone()
        };
        let got = held(
            std::slice::from_ref(&waiting),
            100,
            &reserves,
            receipts.clone(),
            &never,
            &times,
        );
        assert_eq!(got[0].funded_until, None);
        // Closed early: its reserve ended when its money came back, and
        // what it owes her no more.
        let paid = |_: &holder::Contract| Some(900);
        let folded = holder::Contract {
            folded: Some(Txid::from_byte_array([9; 32])),
            ..waiting
        };
        let got = held(&[folded], 100, &reserves, receipts, &paid, &times);
        assert_eq!(
            (got[0].reserve_until, got[0].funded_until),
            (Some(900), Some(900))
        );
        // Not signed, or never to confirm: nothing held.
        let unsigned = contract(2, Phase::Consented, None);
        assert!(held(&[unsigned], 100, &reserves, vec![], &never, &times).is_empty());
    }

    fn range() -> licash_api::ContractRange {
        licash_api::ContractRange {
            min_cap: 131_071,
            max_cap: 67_108_863,
            min_blocks: 432,
            max_blocks: 26_280,
            per_coin: 2,
            reserve: 20_000,
            fee: 3_000,
            ppm_year: 10_000,
            ppm_year_funded: 0,
            year_blocks: licash_api::YEAR_BLOCKS,
            own_setup_fee: None,
            own_setup_bls12_381: false,
        }
    }

    #[test]
    fn a_contract_chosen_is_at_first_what_the_largest_coin_funds_for_half_a_year() {
        // The 10 M sat coin, less the price, 23 000 sat: all hers, the hub
        // adding nothing.
        assert_eq!(suggested(&range(), Some(10_000_000)), (9_977_000, 26_280));
        assert_eq!(suggested(&range(), Some(5_000_000)), (4_977_000, 26_280));
        assert_eq!(suggested(&range(), Some(200_000)), (177_000, 26_280));
        // Too large for any: the largest, within the hub's range and twice
        // the coin.
        assert_eq!(suggested(&range(), Some(90_000_000)), (67_108_863, 26_280));
        assert_eq!(suggested(&range(), Some(100_000)), (131_071, 26_280));
        // No coin, or none large enough: the least.
        assert_eq!(suggested(&range(), None), (131_071, 26_280));
        assert_eq!(suggested(&range(), Some(2_000)), (131_071, 26_280));
        // Half a year, or as long as the hub lets.
        let short = licash_api::ContractRange {
            max_blocks: 4_000,
            ..range()
        };
        assert_eq!(suggested(&short, Some(10_000_000)).1, 4_000);
        // Half a year of Mutinynet's blocks, 20 times as many, as far as
        // the hub lets.
        let quick = licash_api::ContractRange {
            max_blocks: 1_000_000,
            year_blocks: licash::spend::ChainProfile::Mutinynet.blocks_a_year(),
            ..range()
        };
        assert_eq!(suggested(&quick, Some(10_000_000)).1, 525_600);
        let capped = licash_api::ContractRange {
            max_blocks: 52_560,
            ..quick
        };
        assert_eq!(suggested(&capped, Some(10_000_000)).1, 52_560);
    }

    #[test]
    fn a_contract_is_offered_where_it_protects_the_most_for_the_least() {
        let hub = |name: &str, range| (format!("https://{name}"), range);
        // Dearer to open: of a coin she funds whole, what the hub charges
        // on its part is next to nothing, its fee all of it.
        let dear = licash_api::ContractRange {
            ppm_year: 20_000,
            fee: 4_000,
            ..range()
        };
        let small = licash_api::ContractRange {
            max_cap: 1_000_000,
            ..range()
        };
        let hubs = [
            hub("small", small),
            hub("dear", dear),
            hub("cheap", range()),
        ];
        // The 10 M sat coin, spent whole: 9 977 000 sat protected, all but
        // the price hers, at the cheaper. Where 1 M sat is the most a
        // contract protects, none takes so large a coin.
        assert_eq!(
            best(&hubs, 10_000_000),
            Ok(vec!["https://cheap", "https://dear"])
        );
        // A coin of 500 k sat is taken whole there too, and of 800 k sat.
        assert_eq!(best(&hubs[..1], 500_000), Ok(vec!["https://small"]));
        assert_eq!(best(&hubs[..1], 800_000), Ok(vec!["https://small"]));
        // And 1.1 M sat is too much for its largest.
        assert_eq!(best(&hubs[..1], 1_100_000), Err(NoOffer::NoFit));
        // 200 k sat: its reserve no cost, a few thousand sat of fee and
        // interest of it, at each hub; the cheapest first.
        assert_eq!(
            best(&hubs, 200_000),
            Ok(vec!["https://small", "https://cheap", "https://dear"])
        );
        assert_eq!(best(&hubs[2..], 300_000), Ok(vec!["https://cheap"]));
        // At 10 000 sat to open and 20% a year of what the hub funds, the
        // 50 000 sat coin funds 7 659 sat of the least, 131 071 sat: some
        // 22 300 sat of fee and interest, less than half of it. At 30% a
        // year, more: none offered.
        let at = |ppm_year| licash_api::ContractRange {
            fee: 10_000,
            ppm_year,
            ..range()
        };
        assert_eq!(
            best(&[hub("dearer", at(200_000))], 50_000),
            Ok(vec!["https://dearer"])
        );
        assert_eq!(
            best(&[hub("dearest", at(300_000))], 50_000),
            Err(NoOffer::Costly)
        );
        // A coin paying none: none.
        assert_eq!(best(&hubs, 2_000), Err(NoOffer::TooLittle));
        assert!(best(&[], 10_000_000).is_err());
    }

    #[test]
    fn a_contract_chosen_is_of_her_part_its_coin_takes_whole() {
        let range = crate::ContractRange::from(range());
        let with =
            |coin, least, inbound| crate::contract_fit(range, 26_280, coin, least, inbound, 330);
        let fit = |coin, least| with(coin, least, 0);
        let pays = |cap, funded: u64| funded + crate::contract_price(range, cap, 26_280, funded);
        // A coin of 70 k sat takes the least, 131 071 sat, all but the
        // price hers, and none of it left over.
        let small = fit(70_000, 131_071).unwrap();
        assert_eq!(small.cap, 131_071);
        assert!(70_000 - pays(small.cap, small.funded) < 330);
        // The 10 M sat coin: a cap of her part, under 512 sat more to make
        // one, the coin spent whole.
        let big = fit(10_000_000, 131_071).unwrap();
        assert!(licash_api::is_cap(big.cap as u32) && big.cap - big.funded < 512);
        assert!(10_000_000 - pays(big.cap, big.funded) < 330);
        // Or a cap she asks at least, the hub funding the rest.
        let asked = fit(10_000_000, 16_777_215).unwrap();
        assert_eq!(asked.cap, 16_777_215);
        assert!(10_000_000 - pays(asked.cap, asked.funded) < 330);
        // Or inbound past her part, as much as she asks.
        let inbound = with(10_000_000, 131_071, 2_000_000).unwrap();
        assert!(
            inbound.cap - inbound.funded - 2_000_000 < 512,
            "{inbound:?}"
        );
        assert!(10_000_000 - pays(inbound.cap, inbound.funded) < 330);
        // Too small a coin for the least, or beyond the largest contract.
        assert_eq!(fit(23_000, 131_071), None);
        assert_eq!(fit(1_000_000_000, 131_071), None);
    }

    #[test]
    fn inverted_contract_ranges_are_refused_before_suggesting_terms() {
        assert!(check_range(&range()).is_ok());
        let mut inverted = range();
        inverted.min_blocks = inverted.max_blocks + 1;
        assert!(check_range(&inverted).is_err());
        let mut inverted = range();
        inverted.min_cap = inverted.max_cap + 1;
        assert!(check_range(&inverted).is_err());
        let mut single = range();
        single.min_blocks = single.max_blocks;
        single.min_cap = single.max_cap;
        assert!(check_range(&single).is_ok());
        assert_eq!(
            suggested(&single, None),
            (single.min_cap, single.min_blocks)
        );
    }

    #[test]
    fn the_app_prices_a_contract_chosen_as_its_hub_does() {
        let range = crate::ContractRange::from(range());
        assert_eq!(range.api(), super::tests::range());
        // 16 777 215 sat for half a year at 1% a year, over the reserve
        // and fee.
        assert_eq!(crate::contract_price(range, 16_777_215, 26_280, 0), 106_886);
        assert_eq!(crate::contract_price(range, 131_071, 1_000, 0), 23_024);
        // Half of it hers: interest on the hub's half only.
        let fee = crate::contract_fee(range, 16_777_215, 26_280, 8_388_607);
        assert_eq!(
            (fee.opening, fee.interest, fee.interest_funded),
            (3_000, 41_943, 0)
        );
        assert_eq!(
            crate::contract_price(range, 16_777_215, 26_280, 8_388_607),
            20_000 + 3_000 + 41_943
        );
        assert_eq!(crate::contract_cap_at_least(range, 0), Some(131_071));
        assert_eq!(crate::contract_cap_at_least(range, 131_100), Some(131_583));
        assert_eq!(
            crate::contract_cap_at_least(range, 5_000_000),
            Some(5_000_000)
        );
        assert_eq!(crate::contract_cap_at_least(range, 67_108_864), None);
        // A cap past what a hub could offer: priced as the most.
        let most = crate::contract_price(range, u64::from(u32::MAX), 26_280, 0);
        assert_eq!(crate::contract_price(range, u64::MAX, 26_280, 0), most);
        assert_eq!(crate::contract_max_cap(range, 10_000_000), Some(20_000_000));
        assert_eq!(crate::contract_max_cap(range, 65_535), None);
    }
}
