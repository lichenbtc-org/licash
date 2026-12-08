//! The vault calls of the shared view, with the desktop host's names, arguments
//! and records (apps/desktop/host: `contracts`, `contract_quote`,
//! `open_chosen_contract`, `close_contract`, `consent_to_exit`...), over the
//! SDK's wallet: what is read and shaped is the Android core's
//! (`licash_mobile::{contracts, exits, recoveries, safety}`), what is done
//! is the holder's driver (`licash_contracts::holder`).
//!
//! Unlike the desktop host's, an opening does not hold its call: [`Vaults::open`]
//! starts it in the background and answers once it is in the store, or has
//! failed before it was, and its progress shows in the records of
//! [`Vaults::contracts`] as the driver steps. What the driver keeps is the
//! wallet's file, so a page reloaded resumes it ([`Vaults::resume`]) from
//! the step it was at. One drives at a time ([`Vaults`]'s guard), and what
//! changes a contract's course meanwhile waits for it.
//!
//! Safety gates stand inside [`Vaults::open`] ([`check`]): not in memory,
//! none without a chain source, nor where two tabs could drive one vault.
//! Storage the browser has not promised to keep is refused with its own
//! failure (`storage_not_kept`) unless the call says the person knows
//! (`storage_risk_accepted`: the view asks, and calls again). A second
//! tab is what the page's own lock covers: `apps/ui/src/web.tsx` holds the `licash-wallet` lock, never
//! released, from the moment it starts the wallet's worker (a second tab is
//! told Licash is open in another), which ends with the page, the worker with
//! it. It is only absent where there are no Web Locks, which is refused.

use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::pin,
    sync::Arc,
    time::Duration,
};

use futures_util::future::{select, Either};

use licash_contracts::holder::{self, Ask};
use licash_mobile::{
    contracts, exits, recoveries as stages, safety, Contract, ContractInspection, ContractOffer,
    ContractQuote,
};
use licash_wallet::{timer, Transport, Wallet};
use tokio::sync::{Mutex, MutexGuard, Notify, OwnedMutexGuard};

use crate::views::Failure;

/// The slack, in blocks, a safety plan allows a late answer when the view
/// names none, as the desktop host's.
const TIMEOUT_SLACK: u32 = 6;

/// What stands between a page and opening a vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gates {
    /// The wallet is kept in the origin's private file system, not in memory.
    pub opfs: bool,
    /// A chain source is set.
    pub chain: bool,
    /// The browser has Web Locks (the page's guard against a second tab).
    pub locks: bool,
    /// The browser agreed to keep the origin's storage ([`persisted`]).
    pub persisted: bool,
    /// The call said the person knows the browser may delete what the vault
    /// is watched from (`storage_risk_accepted`): opened without that promise.
    pub risk_accepted: bool,
}

/// Whether a vault may open under `gates`: refused, with why, if not.
pub fn check(gates: &Gates) -> Result<(), Failure> {
    let refuse = |reason: &str| Err(Failure::invalid(reason));
    if !gates.opfs {
        return refuse(
            "contracts need the browser's private file system: this wallet is kept in memory, \
             and a reload would lose a contract being opened",
        );
    }
    if !gates.chain {
        return refuse("no chain source: name one in the settings");
    }
    if !gates.locks {
        return refuse("this browser has no Web Locks: a second tab could drive the same contract");
    }
    if !gates.persisted && !gates.risk_accepted {
        // Its own kind, `storage_not_kept`, which the view asks the person
        // about, and calls again with the risk accepted.
        return Err(Failure::storage_not_kept(
            "storage_not_kept: the browser has not promised to keep this wallet's data, which \
             a contract is watched from",
        ));
    }
    Ok(())
}

/// Which contract is opened, of what the view asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The hub's own terms (`open_contract`): `blocks` from now, half a
    /// year by default, within its range, for at most `max_price` sat, none
    /// bounding it by default.
    Plain {
        blocks: Option<u32>,
        max_price: Option<u64>,
    },
    /// Terms chosen within its range (`open_chosen_contract`), paid from
    /// `coin` (`txid:vout`), none for the smallest a contract takes whole.
    Chosen {
        cap: u64,
        blocks: u32,
        max_price: u64,
        coin: Option<String>,
    },
}

/// What the driver is asked, of `asked` at a hub whose range suggests
/// `suggested_blocks` ([`licash_api::ContractRange::suggested_blocks`]).
pub fn ask_of(suggested_blocks: u32, asked: &Asked) -> Result<Ask, Failure> {
    match asked {
        Asked::Plain { blocks, max_price } => Ok(Ask {
            blocks: blocks.unwrap_or(suggested_blocks),
            max_price: max_price.unwrap_or(u64::MAX),
            cap: None,
            inbound: 0,
            deposit: None,
            setup: None,
        }),
        Asked::Chosen {
            cap,
            blocks,
            max_price,
            coin,
        } => {
            let cap = u32::try_from(*cap)
                .map_err(|_| Failure::invalid(format!("a cap of {cap} sat: too large")))?;
            let deposit = coin
                .as_deref()
                .map(|coin| {
                    coin.parse::<bitcoin::OutPoint>()
                        .map_err(|e| Failure::invalid(format!("a coin {coin}: {e}")))
                })
                .transpose()?;
            Ok(Ask {
                blocks: *blocks,
                max_price: *max_price,
                cap: Some(cap),
                inbound: 0,
                deposit,
                setup: None,
            })
        }
    }
}

fn failed(e: anyhow::Error) -> Failure {
    contracts::failed(e).into()
}

fn busy() -> Failure {
    Failure::Pending {
        reason: "a contract is being opened or carried on: wait for it".into(),
    }
}

/// How long a call that changes a contract's course waits for what drives
/// the contracts: each round does, for the seconds it takes to look at them,
/// and an opening or one resumed for the minutes it takes. Past it the call
/// is told to wait, and made again.
const DRIVING_WAIT: Duration = Duration::from_secs(90);

/// What the Bitcoin row says of vaults that nothing watches.
const NOT_WATCHED: &str = "Contracts aren't watched: no chain source";

/// Whether the wallet's file `path` holds a contract, or a forced close,
/// that is not over at `tip` (0 where it is not known: none is then over by
/// its deadline): what is to be carried on whatever the build or the page.
fn unfinished(path: &std::path::Path, tip: u32) -> anyhow::Result<bool> {
    let contracts = holder::list(path)?.iter().any(|c| !c.over(tip));
    // An opening paid for with notes waits for its coin, carried on all the same.
    Ok(contracts
        || holder::paid::list(path)?.iter().any(|p| p.ended.is_none())
        || holder::recovery::recoveries(path)?
            .iter()
            .any(|r| !r.stage.over()))
}

/// The vaults of one open wallet: what drives them, and what it has seen.
pub struct Vaults {
    /// Held by whatever drives a contract (an opening, resuming), for as
    /// long as it does: what changes a contract's course waits for it.
    driving: Arc<Mutex<()>>,
    /// How many calls wait for `driving` that must not wait behind an
    /// opening being resumed (a forced close's): see [`Vaults::unless_urgent`].
    urgent: Cell<u32>,
    /// Woken when one begins to wait.
    urgent_asked: Notify,
    /// Whether a preparation is being started again ([`Vaults::restart_preparing`]):
    /// what drives the contracts is to drop what it is at, and is woken to.
    restarting: Cell<bool>,
    restart_asked: Notify,
    /// The chain's height as last seen.
    seen: Cell<u32>,
    /// What stopped what drives the contracts last, if it did: for the
    /// worker to show, as the wallet has no log in a browser.
    trouble: RefCell<Option<String>>,
    /// Each contract's exit as it stood the last round, for the state the
    /// view reads (`exits`), as the desktop host keeps them.
    exits: RefCell<Vec<exits::ContractExit>>,
    /// How long a call waits for `driving`.
    wait: Duration,
}

impl Default for Vaults {
    fn default() -> Self {
        Self::waiting(DRIVING_WAIT)
    }
}

impl Vaults {
    /// Vaults whose calls wait `wait` at most for what drives the contracts.
    pub fn waiting(wait: Duration) -> Self {
        Self {
            driving: Arc::default(),
            urgent: Cell::default(),
            urgent_asked: Notify::new(),
            restarting: Cell::default(),
            restart_asked: Notify::new(),
            seen: Cell::default(),
            trouble: RefCell::default(),
            exits: RefCell::default(),
            wait,
        }
    }

    /// What drives the contracts, waited for, up to the time a call has:
    /// a round that looks at them is over in seconds, and a call made as it
    /// ran is not to be told to try again for it.
    async fn hold(&self) -> Result<MutexGuard<'_, ()>, Failure> {
        let first = select(
            Box::pin(self.driving.lock()),
            Box::pin(timer::sleep(self.wait)),
        )
        .await;
        match first {
            Either::Left((held, _)) => Ok(held),
            Either::Right(_) => Err(busy()),
        }
    }

    /// As [`Vaults::hold`], for a call that must not wait behind an opening
    /// being resumed: that gives way ([`Vaults::unless_urgent`]) and is gone
    /// on with by the next round, from the step it was at. A forced close has
    /// deadlines (the publication fee's window is about an hour) an opening's
    /// retries (many minutes against a hub that is down) must not eat.
    async fn hold_urgent(&self) -> Result<MutexGuard<'_, ()>, Failure> {
        struct Waiting<'a>(&'a Cell<u32>);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() - 1);
            }
        }
        self.urgent.set(self.urgent.get() + 1);
        let _waiting = Waiting(&self.urgent);
        self.urgent_asked.notify_waiters();
        self.hold().await
    }

    /// `work` (an opening resumed, of retries that take many minutes), or
    /// None, dropped where it was, as soon as a call that must not wait
    /// behind it waits for the driving ([`Vaults::hold_urgent`]): what an
    /// opening has done is in the wallet's file at each of its steps.
    #[cfg_attr(
        not(all(target_family = "wasm", target_os = "unknown")),
        allow(dead_code)
    )]
    async fn unless_urgent<F: Future>(&self, work: F) -> Option<F::Output> {
        let mut asked = pin!(self.urgent_asked.notified());
        // Listening before looking, so that no call is missed between them.
        asked.as_mut().enable();
        if self.urgent.get() > 0 {
            return None;
        }
        match select(Box::pin(work), asked).await {
            Either::Left((done, _)) => Some(done),
            Either::Right(_) => None,
        }
    }

    /// `work` (a driver of openings), or None, dropped where it was, as soon as
    /// a preparation is to be started again ([`Vaults::restart_preparing`]):
    /// what an opening has done is in the wallet's file at each of its steps,
    /// and the step that is not done is stored nowhere.
    #[cfg_attr(
        not(all(target_family = "wasm", target_os = "unknown")),
        allow(dead_code)
    )]
    async fn until_restarted<F: Future>(&self, work: F) -> Option<F::Output> {
        let mut asked = pin!(self.restart_asked.notified());
        // Listening before looking, so that no call is missed between them.
        asked.as_mut().enable();
        if self.restarting.get() {
            return None;
        }
        match select(Box::pin(work), asked).await {
            Either::Left((done, _)) => Some(done),
            Either::Right(_) => None,
        }
    }

    /// Whether a contract is being prepared now: one of the wallet's, not
    /// given up, whose holder is working out the step that follows the hub's
    /// terms (garbling its instances), as [`holder::stepping`] says.
    pub fn preparing<T: Transport>(&self, wallet: &Wallet<T>) -> Result<bool, Failure> {
        let all = holder::list(wallet.path()).map_err(failed)?;
        Ok(all.iter().any(|c| {
            c.phase == holder::Phase::Started
                && c.abandoned.is_none()
                && holder::stepping(&c.id).is_some()
        }))
    }

    /// As [`Vaults::hold`], for a driver that goes on in the background.
    #[cfg_attr(
        not(all(target_family = "wasm", target_os = "unknown")),
        allow(dead_code)
    )]
    async fn hold_owned(&self) -> Result<OwnedMutexGuard<()>, Failure> {
        let driving = Arc::clone(&self.driving);
        let first = select(
            Box::pin(driving.lock_owned()),
            Box::pin(timer::sleep(self.wait)),
        )
        .await;
        match first {
            Either::Left((held, _)) => Ok(held),
            Either::Right(_) => Err(busy()),
        }
    }

    /// What the Bitcoin row says where there is no chain source to watch
    /// the vaults with (none is carried on): nothing if the wallet's file
    /// holds no contract or forced close that is not over, else that they
    /// are not watched. A file that cannot be read is taken to hold one.
    pub fn unwatched<T: Transport>(&self, wallet: &Wallet<T>) {
        let unfinished = unfinished(wallet.path(), self.tip(wallet)).unwrap_or(true);
        *self.trouble.borrow_mut() = unfinished.then(|| NOT_WATCHED.to_owned());
    }

    /// The chain's height as last seen, or the last block the wallet looked
    /// in: 0 if neither is known.
    pub fn tip<T: Transport>(&self, wallet: &Wallet<T>) -> u32 {
        let looked = wallet.silent_next().ok().flatten();
        self.seen
            .get()
            .max(looked.map_or(0, |next| next.saturating_sub(1)))
    }

    /// Why what drives the contracts stopped last, if it did, until it
    /// goes on again.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.borrow().clone()
    }

    /// Each contract's exit as it stood the last round.
    pub fn exits(&self) -> Vec<exits::ContractExit> {
        self.exits.borrow().clone()
    }

    #[cfg_attr(
        not(all(target_family = "wasm", target_os = "unknown")),
        allow(dead_code)
    )]
    fn saw<T: Transport>(&self, wallet: &Wallet<T>, tip: u32) {
        self.seen.set(self.seen.get().max(tip));
        wallet.saw_tip(tip);
    }

    /// The contracts, the newest first, as last seen.
    pub fn contracts<T: Transport>(&self, wallet: &Wallet<T>) -> Result<Vec<Contract>, Failure> {
        let all = holder::list(wallet.path()).map_err(failed)?;
        Ok(contracts::listed(wallet, self.tip(wallet), &all)?)
    }

    /// What opening a contract at `hub` costs now, as it offers.
    pub async fn quote<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        hub: &str,
    ) -> Result<ContractQuote, Failure> {
        Ok(contracts::quote(wallet, self.tip(wallet), hub).await?)
    }

    /// The contract to offer the wallet, if any, or why none is.
    pub async fn offer<T: Transport>(&self, wallet: &Wallet<T>) -> Result<ContractOffer, Failure> {
        Ok(contracts::offer(wallet, self.tip(wallet)).await?)
    }

    pub fn inspection<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        id: &str,
    ) -> Result<ContractInspection, Failure> {
        Ok(contracts::inspection(wallet, self.tip(wallet), id)?)
    }

    /// The latest planned R confirmation of contract `id`, with `exit_margin`
    /// blocks (those she consented to, else the usual).
    pub fn safety<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        id: &str,
        exit_margin: Option<u32>,
        timeout_slack: Option<u32>,
    ) -> Result<safety::ContractSafety, Failure> {
        let margin = match exit_margin {
            Some(margin) => margin,
            None => {
                exits::consent(wallet.path())?.map_or(exits::DEFAULT_EXIT_MARGIN, |c| c.exit_margin)
            }
        };
        let slack = timeout_slack.unwrap_or(TIMEOUT_SLACK);
        Ok(safety::safety(wallet, self.seen.get(), id, margin, slack)?)
    }

    pub fn exit_consent<T: Transport>(
        &self,
        wallet: &Wallet<T>,
    ) -> Result<Option<exits::ExitConsent>, Failure> {
        Ok(exits::consent(wallet.path())?)
    }

    /// Consent to exit contracts ending, her notes paid out to `address`.
    pub async fn consent_to_exit<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        address: &str,
        exit_margin: Option<u32>,
    ) -> Result<exits::ExitConsent, Failure> {
        let _driving = self.hold().await?;
        let margin = exit_margin.unwrap_or(exits::DEFAULT_EXIT_MARGIN);
        Ok(exits::consent_to(wallet, address, margin)?)
    }

    pub async fn revoke_exit_consent<T: Transport>(
        &self,
        wallet: &Wallet<T>,
    ) -> Result<(), Failure> {
        let _driving = self.hold().await?;
        Ok(exits::revoke(wallet.path())?)
    }

    /// The contracts forced closed, the oldest first.
    pub fn recoveries<T: Transport>(
        &self,
        wallet: &Wallet<T>,
    ) -> Result<Vec<stages::Recovery>, Failure> {
        Ok(stages::recoveries(wallet.path())?)
    }

    /// Give up forcing contract `id` closed: only while it is `Claimed`.
    pub async fn give_up_recovery<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        id: &str,
    ) -> Result<(), Failure> {
        let _driving = self.hold().await?;
        let id = stages::contract_id(id)?;
        holder::recovery::give_up(wallet, wallet.path(), &id).map_err(failed)
    }

    /// Let forcing contract `id` closed pay up to `sats` in all for
    /// publishing its claim.
    pub async fn allow_publication_fee<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        id: &str,
        sats: u64,
    ) -> Result<(), Failure> {
        let _driving = self.hold_urgent().await?;
        let id = stages::contract_id(id)?;
        holder::recovery::allow_publication_fee(wallet.path(), &id, sats).map_err(failed)
    }

    /// The contracts paid for with notes, not opened yet.
    pub fn paid_contracts<T: Transport>(
        &self,
        wallet: &Wallet<T>,
    ) -> Result<Vec<contracts::PaidContract>, Failure> {
        Ok(contracts::paid(wallet.path())?)
    }

    /// Close contract `id` early with its hub, cooperatively: the fold's txid.
    pub async fn close<T: Transport, C: holder::Chain>(
        &self,
        wallet: &Wallet<T>,
        chain: &C,
        id: &str,
    ) -> Result<String, Failure> {
        let _driving = self.hold().await?;
        Ok(stages::close(wallet, chain, id).await?)
    }

    /// Force contract `id` closed, its hub silent. Irrevocable once its
    /// request may be in the next block.
    pub async fn force_close<T: Transport, C: holder::Chain>(
        &self,
        wallet: &Wallet<T>,
        chain: &C,
        id: &str,
        trial: stages::DisputeTrial,
    ) -> Result<stages::Recovery, Failure> {
        let _driving = self.hold_urgent().await?;
        Ok(stages::force_close(wallet, chain, id, trial).await?)
    }

    /// The fees of forcing contract `id` closed, checked before she does,
    /// against the rates the chain source recommends now: the chain's own,
    /// where the desktop's asks an explorer she chose (a page reaches only
    /// the hosts its policy names). A warning, never a refusal.
    pub async fn force_close_fees<T: Transport, C: Rated>(
        &self,
        wallet: &Wallet<T>,
        chain: &C,
        id: &str,
    ) -> Result<stages::ForceCloseFees, Failure> {
        let rates = chain.rates().await;
        Ok(stages::force_close_fees(wallet, chain, self.tip(wallet), id, rates).await?)
    }

    /// Take the exit from each live contract a step on through `chain`, as
    /// her consent says, her notes paid out through the first of
    /// `providers` that pays them within the fees the exit judges usual.
    /// Nothing while something drives the contracts. Each contract's exit as
    /// it stands, and kept for the state ([`Vaults::exits`]).
    pub async fn drive_exits<T: Transport, C: holder::Chain>(
        &self,
        wallet: &Wallet<T>,
        chain: &C,
        providers: &[String],
    ) -> Result<Vec<exits::ContractExit>, Failure> {
        let Ok(_driving) = self.driving.try_lock() else {
            return Ok(Vec::new());
        };
        self.exit_step(wallet, chain, providers).await
    }

    /// [`Vaults::drive_exits`], what drives the contracts held already.
    async fn exit_step<T: Transport, C: holder::Chain>(
        &self,
        wallet: &Wallet<T>,
        chain: &C,
        providers: &[String],
    ) -> Result<Vec<exits::ContractExit>, Failure> {
        let margin =
            exits::consent(wallet.path())?.map_or(exits::DEFAULT_EXIT_MARGIN, |c| c.exit_margin);
        let cash_out = Providers { wallet, providers };
        let driven = exits::drive(wallet, chain, &cash_out, margin).await?;
        self.exits.replace(driven.clone());
        Ok(driven)
    }
}

/// A chain that says what fees confirm soon: its (least, next hour's) rates
/// in sat/vB, if it knows.
pub trait Rated: holder::Chain {
    fn rates(&self) -> impl std::future::Future<Output = Option<(f64, f64)>>;
}

/// The swap providers the web wallet is given, as what pays out her notes:
/// those of the exit, to her address, and those of a forced close's fees.
struct Providers<'a, T> {
    wallet: &'a Wallet<T>,
    providers: &'a [String],
}

impl<T: Transport> holder::exit::CashOut for Providers<'_, T> {
    async fn quote_all(
        &self,
        hub: &str,
        address: &str,
    ) -> anyhow::Result<licash_wallet::PayoutQuote> {
        let offers = crate::payouts::offers(
            self.wallet,
            self.providers,
            address,
            None,
            Some(hub.to_owned()),
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        let cheapest = exits::cash_out_choice(offers)?;
        Ok(licash_mobile::payouts::ticketed(self.wallet, &cheapest).await?)
    }
}

impl<T: Transport> stages::Pays for Providers<'_, T> {
    async fn pay(
        &self,
        to: &str,
        amount: u64,
        record: &dyn Fn(&str) -> Result<(), licash_mobile::LicashError>,
    ) -> Result<String, licash_mobile::LicashError> {
        let unavailable = |e: Failure| licash_mobile::LicashError::Unavailable {
            reason: e.to_string(),
        };
        let quote = crate::payouts::quote(self.wallet, self.providers, to, Some(amount), None)
            .await
            .map_err(unavailable)?;
        // The others are asked for only if this one fails before a lock.
        let others = |address: String, asked: Option<u64>, hub: String| async move {
            crate::payouts::offers(self.wallet, self.providers, &address, asked, Some(hub))
                .await
                .map_err(unavailable)
        };
        let paid = licash_mobile::payouts::pay_out_recorded(
            self.wallet,
            quote,
            Some(amount),
            record,
            others,
        )
        .await?;
        Ok(paid.id)
    }
}

/// What starts the driver in the background: a browser's worker, which has
/// no threads and spawns a future on its own event loop.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod background {
    use std::{collections::HashSet, rc::Rc, time::Duration};

    use futures_util::future::{select, Either};
    use licash_mobile::LicashError;
    use licash_wallet::timer;
    use tokio::sync::oneshot;

    use super::*;

    /// How often the store is looked in for an opening just started.
    const LOOK: Duration = Duration::from_millis(250);

    impl Vaults {
        /// Open a contract at `hub` as `asked`, in the background: the record
        /// of the opening once the driver has it in the wallet's file, or why
        /// it failed before. The driver goes on after, and a reload resumes
        /// it ([`Vaults::resume`]).
        pub async fn open<T, C>(
            self: &Rc<Self>,
            wallet: Rc<Wallet<T>>,
            chain: C,
            gates: Gates,
            hub: &str,
            asked: Asked,
        ) -> Result<Contract, Failure>
        where
            T: Transport + 'static,
            C: holder::Chain + 'static,
        {
            check(&gates)?;
            let (hub, terms) = contracts::contracting_hub(&wallet, hub)?;
            let ask = ask_of(terms.range.suggested_blocks(), &asked)?;
            // Garbled by workers: an opening no worker can carry (their script
            // not found, as under a deploy replaced beneath an open tab, or
            // blocked) fails here with why, as other refusals do, and asked
            // again once it can; not after waiting on a worker that never
            // answers.
            crate::garble::pool::ready().await.map_err(|e| {
                Failure::unavailable(format!("{e:#}: reload the page and try again"))
            })?;
            let driving = self.hold_owned().await?;
            let path = wallet.path().to_owned();
            let known: HashSet<[u8; 32]> = holder::list(&path)
                .map_err(failed)?
                .into_iter()
                .map(|c| c.id)
                .collect();
            let (sender, receiver) = oneshot::channel();
            {
                let (this, wallet) = (Rc::clone(self), Rc::clone(&wallet));
                wasm_bindgen_futures::spawn_local(async move {
                    let _driving = driving;
                    let opened = async {
                        let tip = chain
                            .height()
                            .await
                            .map_err(|reason| LicashError::Unavailable { reason })?;
                        this.saw(&wallet, tip);
                        holder::open_with(&wallet, &chain, wallet.path(), &hub, ask)
                            .await
                            .map_err(contracts::unavailable)
                    };
                    // Dropped, its sender with it, if a preparation is started
                    // again: the opening is in the store by then, as the caller
                    // has its record, and is carried on from there.
                    if let Some(done) = this.until_restarted(opened).await {
                        let _ = sender.send(done);
                    }
                });
            }
            // The first of the opening's end and its first sight in the store.
            let appeared = async {
                loop {
                    timer::sleep(LOOK).await;
                    let all = holder::list(&path).map_err(failed)?;
                    if let Some(found) = all.into_iter().find(|c| !known.contains(&c.id)) {
                        return Ok::<_, Failure>(found);
                    }
                }
            };
            let record = |contract: &holder::Contract| -> Result<Contract, Failure> {
                // Protecting nothing before its funding is buried.
                let reserve = holder::reserves(&path, std::slice::from_ref(contract))
                    .map_err(failed)?
                    .get(&contract.id)
                    .copied();
                let tip = self.tip(&wallet);
                Ok(contracts::contract_record(
                    &wallet, tip, contract, 0, reserve,
                ))
            };
            let first = select(receiver, Box::pin(appeared)).await;
            match first {
                Either::Left((done, _)) => {
                    let opened = done.map_err(|_| Failure::failed("the opening stopped"))?;
                    record(&opened?)
                }
                Either::Right((seen, _)) => record(&seen?),
            }
        }

        /// Carry on, in the background, the contracts opening, those whose
        /// funding is to be seen, and the forced closes: each round, and once
        /// the wallet is open, so that a page reloaded resumes an opening
        /// from its last step. Nothing if something drives them already.
        /// `make` makes a chain, as the driver is given one of its own and
        /// the wallet another to check the locks it reveals preimages of
        /// against. Whether it began.
        pub fn resume<T, C>(
            self: &Rc<Self>,
            wallet: Rc<Wallet<T>>,
            make: impl Fn() -> C + 'static,
            providers: Vec<String>,
        ) -> bool
        where
            T: Transport + 'static,
            C: holder::Chain + Send + Sync + 'static,
        {
            let Ok(driving) = Arc::clone(&self.driving).try_lock_owned() else {
                return false;
            };
            self.drive(driving, wallet, make, providers);
            true
        }

        /// Start again, from its stored step, the preparation of the
        /// contract being opened, as a page reloaded does: what drives the
        /// contracts drops what it is at (garbling the instances, which is
        /// stored nowhere), the garbling workers are ended, and the contracts
        /// are carried on again, the preparation counting from 0. The hub is
        /// sent her Open again, which it answers as it did
        /// (`licash_contract::opening`: the same Open is answered with the
        /// terms already made). Refused, with why, if none is being prepared.
        pub async fn restart_preparing<T, C>(
            self: &Rc<Self>,
            wallet: Rc<Wallet<T>>,
            make: impl Fn() -> C + 'static,
            providers: Vec<String>,
        ) -> Result<(), Failure>
        where
            T: Transport + 'static,
            C: holder::Chain + Send + Sync + 'static,
        {
            if !self.preparing(&wallet)? {
                return Err(Failure::invalid("No contract is being prepared now."));
            }
            self.restarting.set(true);
            self.restart_asked.notify_waiters();
            // What drove them is gone, and has let go, once this has them.
            let held = self.hold_owned().await;
            self.restarting.set(false);
            let driving = held?;
            crate::garble::pool::end();
            self.drive(driving, wallet, make, providers);
            Ok(())
        }

        /// The contracts carried on in the background, by whoever `driving`
        /// is the guard of.
        fn drive<T, C>(
            self: &Rc<Self>,
            driving: OwnedMutexGuard<()>,
            wallet: Rc<Wallet<T>>,
            make: impl Fn() -> C + 'static,
            providers: Vec<String>,
        ) where
            T: Transport + 'static,
            C: holder::Chain + Send + Sync + 'static,
        {
            let this = Rc::clone(self);
            wasm_bindgen_futures::spawn_local(async move {
                let _driving = driving;
                let chain = make();
                if let Ok(tip) = chain.height().await {
                    this.saw(&wallet, tip);
                }
                // What the checkpoints of the locks paying her are checked
                // against, before their preimages are revealed.
                holder::activation::see_chain(&wallet, make());
                let mut trouble = None;
                // The fees of the forced closes paid out of her notes where
                // her coins hold too little, then each carried on even if
                // the others could not be: a forced close has deadlines of
                // its own, so before the openings, whose retries take
                // minutes.
                let pays = Providers {
                    wallet: &wallet,
                    providers: &providers,
                };
                stages::fund_recoveries(&wallet, &chain, &pays).await;
                if let Err(e) = stages::advance(&wallet, &chain).await {
                    trouble = Some(format!("forced closes not carried on: {e:#}"));
                }
                // Her exit from contracts ending, as consent says: what it
                // cannot do is each contract's own `error`.
                if let Err(e) = this.exit_step(&wallet, &chain, &providers).await {
                    trouble = trouble.or(Some(format!("exits not carried on: {e}")));
                }
                // The openings last, and given up for a forced close that
                // asks to be made: the next round goes on with them.
                let resumed = this
                    .unless_urgent(this.until_restarted(holder::resume(
                        &wallet,
                        &chain,
                        wallet.path(),
                    )))
                    .await
                    .flatten();
                if let Some(Err(e)) = resumed {
                    trouble = trouble.or(Some(format!("contracts not carried on: {e:#}")));
                }
                *this.trouble.borrow_mut() = trouble;
            });
        }
    }

    /// How long the browser is waited on to agree to keep the storage, where
    /// the worker may ask it (a prompt is the person's to answer).
    const PERSIST_WAIT: Duration = Duration::from_secs(20);

    /// Whether the browser keeps the origin's storage: what
    /// `navigator.storage.persisted()` says, which a worker may read. The
    /// asking is the page's (`web.tsx` asks at its start, and before it
    /// opens a vault): Chromium's workers have no `persist()`, and where one
    /// has it (Firefox's) it is asked here, a prompt waited on for a while.
    pub async fn persisted() -> bool {
        use js_sys::{Function, Promise, Reflect};
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;

        async fn ask(storage: &wasm_bindgen::JsValue, method: &str) -> Option<bool> {
            let call: Function = Reflect::get(storage, &method.into())
                .ok()?
                .dyn_into()
                .ok()?;
            let promise: Promise = call.call0(storage).ok()?.dyn_into().ok()?;
            JsFuture::from(promise).await.ok()?.as_bool()
        }
        let navigator = Reflect::get(&js_sys::global(), &"navigator".into());
        let Some(storage) = navigator
            .ok()
            .and_then(|n| Reflect::get(&n, &"storage".into()).ok())
            .filter(|s| !s.is_undefined())
        else {
            return false;
        };
        if ask(&storage, "persisted").await == Some(true) {
            return true;
        }
        let asked = Box::pin(ask(&storage, "persist"));
        let first = select(asked, Box::pin(timer::sleep(PERSIST_WAIT))).await;
        match first {
            Either::Left((granted, _)) => granted == Some(true),
            Either::Right(_) => false,
        }
    }

    /// Whether the worker has Web Locks.
    pub fn has_locks() -> bool {
        js_sys::Reflect::get(&js_sys::global(), &"navigator".into())
            .ok()
            .and_then(|n| js_sys::Reflect::get(&n, &"locks".into()).ok())
            .is_some_and(|locks| !locks.is_undefined())
    }

    /// The gates as the browser stands: `opfs` (the wallet is kept in the
    /// private file system) and `chain` (a source is set) are the worker's to
    /// say; the storage is asked to persist, which may show the person a
    /// prompt, and only where nothing else refuses.
    pub async fn gates(opfs: bool, chain: bool) -> Gates {
        Gates {
            opfs,
            chain,
            locks: has_locks(),
            persisted: opfs && chain && persisted().await,
            risk_accepted: false,
        }
    }
}

// Until the worker calls them.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
#[allow(unused_imports)]
pub use background::{gates, has_locks, persisted};

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> Gates {
        Gates {
            opfs: true,
            chain: true,
            locks: true,
            persisted: true,
            risk_accepted: false,
        }
    }

    #[test]
    fn a_vault_opens_only_where_every_gate_is_passed() {
        assert!(check(&open()).is_ok());
        let says = |gates: Gates| check(&gates).unwrap_err().to_string();
        let shut = |gates| says(gates);
        assert!(shut(Gates {
            opfs: false,
            ..open()
        })
        .contains("in memory"));
        assert!(shut(Gates {
            chain: false,
            ..open()
        })
        .contains("no chain source"));
        assert!(shut(Gates {
            locks: false,
            ..open()
        })
        .contains("Web Locks"));
        // Storage not promised kept: its own failure, unless the risk is
        // accepted; the others stay refusals whatever is accepted.
        let unkept = Gates {
            persisted: false,
            ..open()
        };
        let refused = check(&unkept).unwrap_err();
        assert!(
            matches!(refused, Failure::StorageNotKept { .. }),
            "{refused}"
        );
        let json = refused.json();
        assert_eq!(json["kind"], "storage_not_kept");
        assert!(json["message"]
            .as_str()
            .unwrap()
            .contains("storage_not_kept"));
        assert!(check(&Gates {
            risk_accepted: true,
            ..unkept
        })
        .is_ok());
        for hard in [
            Gates {
                opfs: false,
                ..unkept
            },
            Gates {
                chain: false,
                ..unkept
            },
            Gates {
                locks: false,
                ..unkept
            },
        ] {
            let hard = Gates {
                risk_accepted: true,
                ..hard
            };
            assert!(
                matches!(check(&hard).unwrap_err(), Failure::Invalid { .. }),
                "{hard:?}"
            );
        }
        // Memory first, whatever else is wrong.
        let none = Gates {
            opfs: false,
            chain: false,
            locks: false,
            persisted: false,
            risk_accepted: false,
        };
        assert!(says(none).contains("in memory"));
    }

    #[test]
    fn the_hubs_own_terms_ask_its_least_blocks_and_no_ceiling() {
        let plain = |blocks, max_price| Asked::Plain { blocks, max_price };
        let ask = ask_of(1_000, &plain(None, None)).unwrap();
        assert_eq!(
            (ask.blocks, ask.max_price, ask.cap),
            (1_000, u64::MAX, None)
        );
        let ask = ask_of(1_000, &plain(Some(5_000), Some(40_000))).unwrap();
        assert_eq!((ask.blocks, ask.max_price), (5_000, 40_000));
        assert_eq!((ask.inbound, ask.deposit, ask.setup), (0, None, None));
    }

    #[test]
    fn chosen_terms_name_a_cap_and_the_coin_that_pays() {
        let chosen = |cap: u64, coin: Option<&str>| Asked::Chosen {
            cap,
            blocks: 26_000,
            max_price: 33_000,
            coin: coin.map(str::to_owned),
        };
        let coin = format!("{}:1", "ab".repeat(32));
        let ask = ask_of(1_000, &chosen(4_096, Some(&coin))).unwrap();
        assert_eq!(
            (ask.blocks, ask.max_price, ask.cap),
            (26_000, 33_000, Some(4_096))
        );
        assert_eq!(ask.deposit.unwrap().to_string(), coin);
        // None named: the smallest that a contract takes whole.
        assert_eq!(ask_of(1_000, &chosen(4_096, None)).unwrap().deposit, None);
        // A cap past what a contract counts, or a coin that is none.
        let error = ask_of(1_000, &chosen(u64::from(u32::MAX) + 1, None)).unwrap_err();
        assert!(error.to_string().contains("too large"), "{error}");
        let error = ask_of(1_000, &chosen(4_096, Some("not a coin"))).unwrap_err();
        assert!(error.to_string().contains("not a coin"), "{error}");
    }

    /// A wallet that has opened no vault lists none and plans none, and what
    /// needs one is refused, while what drives a contract holds up what would
    /// change its course.
    #[tokio::test]
    async fn a_wallet_with_no_vault_lists_none_and_refuses_what_needs_one() {
        use crate::esplora::tests::{Chain, Fake};
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            licash::spend::ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        let vaults = Vaults::default();
        assert!(vaults.contracts(&wallet).unwrap().is_empty());
        assert!(vaults.recoveries(&wallet).unwrap().is_empty());
        assert!(vaults.paid_contracts(&wallet).unwrap().is_empty());
        assert!(vaults.exit_consent(&wallet).unwrap().is_none());
        let id = "00".repeat(32);
        assert!(vaults.inspection(&wallet, "not an id").is_err());
        assert!(vaults.safety(&wallet, &id, None, None).is_err());
        assert!(vaults.give_up_recovery(&wallet, &id).await.is_err());
        assert!(vaults
            .allow_publication_fee(&wallet, &id, 1_000)
            .await
            .is_err());
        let address = wallet.fallback_address().unwrap().to_string();
        let error = vaults
            .consent_to_exit(&wallet, &address, None)
            .await
            .unwrap_err();
        assert!(matches!(error, Failure::Invalid { .. }), "{error}");
        // The quote of a hub the wallet does not use.
        let error = vaults
            .quote(&wallet, "https://nowhere.test")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no hub you use"), "{error}");
        // What drives a contract holds up what changes its course, for
        // as long as a call waits, then it is told to wait.
        let vaults = Vaults::waiting(Duration::from_millis(50));
        let held = Arc::clone(&vaults.driving).try_lock_owned().unwrap();
        for held_up in [
            vaults
                .consent_to_exit(&wallet, &address, None)
                .await
                .map(drop),
            vaults.revoke_exit_consent(&wallet).await,
            vaults.give_up_recovery(&wallet, &id).await,
            vaults.allow_publication_fee(&wallet, &id, 1).await,
        ] {
            assert!(matches!(held_up, Err(Failure::Pending { .. })));
        }
        drop(held);
        // Released within it, the call is made, and answers as it would.
        let vaults = Vaults::waiting(Duration::from_secs(30));
        let held = Arc::clone(&vaults.driving).try_lock_owned().unwrap();
        let (answer, ()) = tokio::join!(vaults.give_up_recovery(&wallet, &id), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            drop(held);
        });
        let error = answer.unwrap_err();
        assert!(!matches!(error, Failure::Pending { .. }), "{error}");
    }

    /// A forced close's call does not wait behind an opening stuck retrying:
    /// the opening resumed gives way as soon as it asks, and goes on when
    /// none asks; a call that is not urgent does not make it give way.
    #[tokio::test]
    async fn an_urgent_call_is_not_held_up_by_an_opening_stuck_retrying() {
        let vaults = Vaults::waiting(Duration::from_secs(30));
        let driving = Arc::clone(&vaults.driving).try_lock_owned().unwrap();
        let round = async {
            let stuck = vaults.unless_urgent(std::future::pending::<()>()).await;
            drop(driving);
            stuck
        };
        let urgent = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let asked = std::time::Instant::now();
            let held = vaults.hold_urgent().await.unwrap();
            (asked.elapsed(), held)
        };
        let (stuck, (waited, held)) = tokio::join!(round, urgent);
        assert!(stuck.is_none());
        assert!(waited < Duration::from_secs(5), "{waited:?}");
        drop(held);
        // Nobody asks now: an opening resumed is carried to its end.
        assert_eq!(vaults.unless_urgent(async { 7 }).await, Some(7));
        // One that asked before it began is not waited behind either.
        let waiting = vaults.urgent.get();
        vaults.urgent.set(waiting + 1);
        assert_eq!(vaults.unless_urgent(async { 7 }).await, None);
        vaults.urgent.set(waiting);
    }

    /// Without a chain source, the Bitcoin row says vaults are not watched
    /// where one is not over, and nothing where there is none, or where it is
    /// over.
    #[test]
    fn vaults_nothing_watches_are_said_on_the_bitcoin_row() {
        use crate::esplora::tests::{Chain, Fake};
        let dir = tempfile::tempdir().unwrap();
        let wallet = Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            licash::spend::ChainProfile::Core30DefaultRegtest,
            Fake::new(Chain::new(3)),
        )
        .unwrap();
        let vaults = Vaults::default();
        vaults.unwatched(&wallet);
        assert_eq!(vaults.trouble(), None);
        licash_contracts::holder::seed_contract(
            wallet.path(),
            "https://hub.example",
            &Default::default(),
        )
        .unwrap();
        vaults.unwatched(&wallet);
        assert_eq!(
            vaults.trouble().as_deref(),
            Some("Contracts aren't watched: no chain source")
        );
        // Past its close (block 500), nothing is left to carry on.
        vaults.saw(&wallet, 600);
        vaults.unwatched(&wallet);
        assert_eq!(vaults.trouble(), None);
    }

    #[test]
    fn what_changes_a_contract_waits_for_what_drives_it() {
        let vaults = Vaults::default();
        let held = Arc::clone(&vaults.driving).try_lock_owned().unwrap();
        assert!(vaults.driving.try_lock().is_err());
        assert!(matches!(busy(), Failure::Pending { .. }));
        drop(held);
        assert!(vaults.driving.try_lock().is_ok());
    }
}
