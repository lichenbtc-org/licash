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
//! none without a chain source, nor without storage the browser agreed to
//! keep, nor where two tabs could drive one vault. That one the page's own
//! lock covers: `apps/ui/src/web.tsx` holds the `licash-wallet` lock, never
//! released, from the moment it starts the wallet's worker (a second tab is
//! told Licash is open in another), which ends with the page, the worker with
//! it. It is only absent where there are no Web Locks, which is refused.

use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use licash_contracts::holder::{self, Ask};
use licash_mobile::{
    contracts, exits, recoveries as stages, safety, Contract, ContractInspection, ContractOffer,
    ContractQuote,
};
use licash_wallet::{Transport, Wallet};
use tokio::sync::Mutex;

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
}

/// Whether a vault may open under `gates`: refused, with why, if not.
pub fn check(gates: &Gates) -> Result<(), Failure> {
    let refuse = |reason: &str| Err(Failure::invalid(reason));
    if !gates.opfs {
        return refuse(
            "vaults need the browser's private file system: this wallet is kept in memory, \
             and a reload would lose a vault being opened",
        );
    }
    if !gates.chain {
        return refuse("no chain source: name one in the settings");
    }
    if !gates.locks {
        return refuse("this browser has no Web Locks: a second tab could drive the same vault");
    }
    if !gates.persisted {
        return refuse(
            "the browser did not agree to keep this wallet's data: vaults need storage it \
             does not clear",
        );
    }
    Ok(())
}

/// Which contract is opened, of what the view asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The hub's own terms (`open_contract`): `blocks` from now, as soon as
    /// its range allows by default, for at most `max_price` sat, none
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

/// What the driver is asked, of `asked` at a hub whose range's least is
/// `min_blocks`.
pub fn ask_of(min_blocks: u32, asked: &Asked) -> Result<Ask, Failure> {
    match asked {
        Asked::Plain { blocks, max_price } => Ok(Ask {
            blocks: blocks.unwrap_or(min_blocks),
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
        reason: "a vault is being opened or carried on: wait for it".into(),
    }
}

/// The vaults of one open wallet: what drives them, and what it has seen.
#[derive(Default)]
pub struct Vaults {
    /// Held by whatever drives a contract (an opening, resuming), for as
    /// long as it does: what changes a contract's course waits for it.
    driving: Arc<Mutex<()>>,
    /// The chain's height as last seen.
    seen: Cell<u32>,
    /// What stopped what drives the contracts last, if it did: for the
    /// worker to show, as the wallet has no log in a browser.
    trouble: RefCell<Option<String>>,
}

impl Vaults {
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
    pub fn consent_to_exit<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        address: &str,
        exit_margin: Option<u32>,
    ) -> Result<exits::ExitConsent, Failure> {
        let _driving = self.driving.try_lock().map_err(|_| busy())?;
        let margin = exit_margin.unwrap_or(exits::DEFAULT_EXIT_MARGIN);
        Ok(exits::consent_to(wallet, address, margin)?)
    }

    pub fn revoke_exit_consent<T: Transport>(&self, wallet: &Wallet<T>) -> Result<(), Failure> {
        let _driving = self.driving.try_lock().map_err(|_| busy())?;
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
    pub fn give_up_recovery<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        id: &str,
    ) -> Result<(), Failure> {
        let _driving = self.driving.try_lock().map_err(|_| busy())?;
        let id = stages::contract_id(id)?;
        holder::recovery::give_up(wallet, wallet.path(), &id).map_err(failed)
    }

    /// Let forcing contract `id` closed pay up to `sats` in all for
    /// publishing its claim.
    pub fn allow_publication_fee<T: Transport>(
        &self,
        wallet: &Wallet<T>,
        id: &str,
        sats: u64,
    ) -> Result<(), Failure> {
        let _driving = self.driving.try_lock().map_err(|_| busy())?;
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
        let _driving = self.driving.try_lock().map_err(|_| busy())?;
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
        let _driving = self.driving.try_lock().map_err(|_| busy())?;
        Ok(stages::force_close(wallet, chain, id, trial).await?)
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
            let ask = ask_of(terms.range.min_blocks, &asked)?;
            let driving = Arc::clone(&self.driving)
                .try_lock_owned()
                .map_err(|_| busy())?;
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
                    let _ = sender.send(opened.await);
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
        ) -> bool
        where
            T: Transport + 'static,
            C: holder::Chain + Send + Sync + 'static,
        {
            let Ok(driving) = Arc::clone(&self.driving).try_lock_owned() else {
                return false;
            };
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
                if let Err(e) = holder::resume(&wallet, &chain, wallet.path()).await {
                    trouble = Some(format!("vaults not carried on: {e:#}"));
                }
                // Carried on even if the others could not be: a forced close
                // has deadlines of its own.
                if let Err(e) = stages::advance(&wallet, &chain).await {
                    trouble = trouble.or(Some(format!("forced closes not carried on: {e:#}")));
                }
                *this.trouble.borrow_mut() = trouble;
            });
            true
        }
    }

    /// Whether the browser agreed to keep the origin's storage: asked once,
    /// and then it is known, as `navigator.storage.persist()` answers.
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
        ask(&storage, "persist").await == Some(true)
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
        assert!(shut(Gates {
            persisted: false,
            ..open()
        })
        .contains("agree to keep"));
        // Memory first, whatever else is wrong.
        let none = Gates {
            opfs: false,
            chain: false,
            locks: false,
            persisted: false,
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
        assert!(vaults.give_up_recovery(&wallet, &id).is_err());
        assert!(vaults.allow_publication_fee(&wallet, &id, 1_000).is_err());
        let address = wallet.fallback_address().unwrap().to_string();
        let error = vaults.consent_to_exit(&wallet, &address, None).unwrap_err();
        assert!(matches!(error, Failure::Invalid { .. }), "{error}");
        // The quote of a hub the wallet does not use.
        let error = vaults
            .quote(&wallet, "https://nowhere.test")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no hub you use"), "{error}");
        // What drives a contract holds up what changes its course.
        let held = Arc::clone(&vaults.driving).try_lock_owned().unwrap();
        for held_up in [
            vaults.consent_to_exit(&wallet, &address, None).map(drop),
            vaults.revoke_exit_consent(&wallet),
            vaults.give_up_recovery(&wallet, &id),
            vaults.allow_publication_fee(&wallet, &id, 1),
        ] {
            assert!(matches!(held_up, Err(Failure::Pending { .. })));
        }
        drop(held);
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
