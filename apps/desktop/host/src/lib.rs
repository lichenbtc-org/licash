//! The Licash desktop wallet's host: the mobile apps' wallet
//! ([`licash_mobile::Wallet`]) in a directory of its own, its rounds, and
//! the calls the shared web view makes of it, by name with JSON arguments
//! ([`Host::call`]). What the view shows of the host ([`State`]) is pushed
//! to it as it changes.
//!
//! For test networks only: a wallet of Bitcoin's is neither made nor
//! opened. Bitcoin is read from an Esplora server or a node, trusted for
//! the chain ([`Chain`]), through Tor if the wallet goes through it.

mod chain;
mod rounds;

pub use chain::{default_source, Chain};

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use licash_chain_client::Source;
use licash_mobile::{
    wallet_exists, Activity, ChainSource, Kind, LicashError, LnurlPay, Network, PayoutQuote, Scan,
    TorClient, Wallet,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};

/// What the web view shows of the host, pushed to it as it changes.
#[derive(Clone, Debug, Default, Serialize)]
pub struct State {
    /// Whether a wallet is open: none before one is made or restored.
    pub open: bool,
    pub network: Option<Network>,
    /// Where Bitcoin is read, as it shows (never its credentials): none
    /// on regtest unless told.
    pub chain: Option<String>,
    /// Whether hubs, relays and the chain are reached through Tor.
    pub tor: bool,
    /// The last look in blocks for payments.
    pub scan: Option<Scan>,
    /// Payments on Bitcoin on their way to the wallet.
    pub incoming: Vec<Activity>,
    /// Why the last round, or the opening, fell short.
    pub problem: Option<String>,
    /// Counted up whenever what the wallet holds may have changed: the
    /// view then asks again for what it shows.
    pub revision: u64,
}

/// What the user chose, kept in `desktop.json` beside the wallet. Absent,
/// the defaults: the network's usual chain source, and no Tor.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// The chain source's URL, as [`Source`] reads it: the network's
    /// default ([`default_source`]) if none.
    chain: Option<String>,
    tor: bool,
}

/// The wallet open, and what it reads Bitcoin through.
struct Open {
    wallet: Arc<Wallet>,
    chain: Option<Arc<Chain>>,
    /// Whether the chain source was found to serve the wallet's network:
    /// asked once, at the first round that reaches it.
    checked: Mutex<bool>,
}

/// The desktop wallet's host, over one directory, which no other host
/// holds while it lives.
pub struct Host {
    dir: PathBuf,
    _lock: File,
    open: Mutex<Option<Arc<Open>>>,
    /// Held by each call that changes what the wallet holds, and by each
    /// step of a round, as the Android app's: one at a time.
    busy: Mutex<()>,
    /// The Tor client, made the first time Tor is turned on, kept since.
    tor: Mutex<Option<Arc<TorClient>>>,
    state: Mutex<State>,
    told: Box<dyn Fn(&State) + Send + Sync>,
    /// Set to start the next round at once.
    wake: (Mutex<bool>, Condvar),
    stopped: std::sync::atomic::AtomicBool,
    /// When the hubs were last asked what they serve.
    learned: Mutex<Option<Instant>>,
}

/// A call refused or failed, as the view reads it: the wallet's error
/// ([`LicashError`]), tagged by `kind`, with its `message`.
pub type Failure = Value;

/// The wallet's error `e`, as the view reads it.
pub fn failure(e: LicashError) -> Failure {
    let message = e.to_string();
    let mut value = serde_json::to_value(&e).unwrap_or_else(|_| json!({"kind": "failed"}));
    value["message"] = message.into();
    value
}

fn invalid(reason: impl Into<String>) -> Failure {
    failure(LicashError::Invalid {
        reason: reason.into(),
    })
}

fn unavailable(reason: impl Into<String>) -> Failure {
    failure(LicashError::Unavailable {
        reason: reason.into(),
    })
}

fn args_of<T: DeserializeOwned>(args: Value) -> Result<T, Failure> {
    let args = if args.is_null() { json!({}) } else { args };
    serde_json::from_value(args).map_err(|e| invalid(format!("arguments: {e}")))
}

fn answer(value: impl Serialize) -> Result<Value, Failure> {
    serde_json::to_value(value).map_err(|e| {
        failure(LicashError::Failed {
            reason: e.to_string(),
        })
    })
}

/// Refused unless a test network: Bitcoin's waits for a light client, a
/// signed installer and the seed kept apart.
fn testing_only(network: Network) -> Result<(), Failure> {
    match network {
        Network::Bitcoin => Err(invalid(
            "this build of Licash is for test networks: Bitcoin comes in a later one",
        )),
        Network::Signet | Network::Mutinynet | Network::Regtest => Ok(()),
    }
}

fn settings_file(dir: &Path) -> PathBuf {
    dir.join("desktop.json")
}

/// The settings kept, the defaults if none: refused, never overwritten,
/// if unreadable.
fn read_settings(dir: &Path) -> Result<Settings, Failure> {
    match std::fs::read(settings_file(dir)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| invalid(format!("{}: {e}", settings_file(dir).display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(invalid(format!("{}: {e}", settings_file(dir).display()))),
    }
}

fn write_settings(dir: &Path, settings: &Settings) -> Result<(), Failure> {
    let bytes = serde_json::to_vec_pretty(settings).map_err(|e| invalid(e.to_string()))?;
    let path = settings_file(dir);
    let temporary = path.with_extension("json.new");
    std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, &path))
        .map_err(|e| invalid(format!("{}: {e}", path.display())))
}

/// What `create` and `restore` are asked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Making {
    network: Network,
    /// The 24 words of the wallet restored.
    #[serde(default)]
    words: Option<String>,
    /// The height from which a wallet restored looks for its coins.
    #[serde(default)]
    birthday: Option<u32>,
    #[serde(default)]
    chain: Option<String>,
    #[serde(default)]
    tor: bool,
}

/// What `settings` is asked: each left as it is if absent, the chain
/// source back to its default if empty.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Changing {
    #[serde(default)]
    chain: Option<String>,
    #[serde(default)]
    tor: Option<bool>,
}

impl Host {
    /// The host of the wallet in `dir`, if any, opened at once, telling
    /// `told` its state as it changes. Refused while another host holds
    /// `dir`: two live copies of a wallet can lose its money.
    pub fn new(
        dir: impl Into<PathBuf>,
        told: impl Fn(&State) + Send + Sync + 'static,
    ) -> Result<Arc<Self>, Failure> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir).map_err(|e| invalid(format!("{}: {e}", dir.display())))?;
        let lock = File::create(dir.join("desktop.lock"))
            .map_err(|e| invalid(format!("{}: {e}", dir.display())))?;
        lock.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => {
                invalid("this wallet is open in another Licash window already")
            }
            std::fs::TryLockError::Error(e) => invalid(format!("{}: {e}", dir.display())),
        })?;
        let host = Arc::new(Self {
            dir,
            _lock: lock,
            open: Mutex::default(),
            busy: Mutex::default(),
            tor: Mutex::default(),
            state: Mutex::default(),
            told: Box::new(told),
            wake: (Mutex::new(false), Condvar::new()),
            stopped: Default::default(),
            learned: Mutex::default(),
        });
        if wallet_exists(host.dir.display().to_string()) {
            if let Err(e) = host.reopen() {
                let message = e["message"].as_str().unwrap_or_default().to_owned();
                host.update(|state| state.problem = Some(message));
            }
        }
        Ok(host)
    }

    /// The state as it stands.
    pub fn state(&self) -> State {
        lock(&self.state).clone()
    }

    /// Answer the call `method` with its arguments `args`, an object
    /// naming them (or null for none): blocking, called off the view's
    /// thread.
    pub fn call(&self, method: &str, args: Value) -> Result<Value, Failure> {
        match method {
            "state" => answer(self.state()),
            "create" | "restore" => {
                let making: Making = args_of(args)?;
                if (method == "restore") != making.words.is_some() {
                    return Err(invalid(
                        "a wallet restored, and only one, is given its words",
                    ));
                }
                self.make(making)?;
                answer(self.state())
            }
            "settings" => {
                self.change(args_of(args)?)?;
                answer(self.state())
            }
            "wake" => {
                self.wake();
                answer(())
            }
            _ => self.wallet_call(method, args),
        }
    }

    /// Start the next round now.
    pub fn wake(&self) {
        *lock(&self.wake.0) = true;
        self.wake.1.notify_all();
    }

    fn current(&self) -> Option<Arc<Open>> {
        lock(&self.open).clone()
    }

    fn hold(&self) -> MutexGuard<'_, ()> {
        lock(&self.busy)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let state = {
            let mut state = lock(&self.state);
            change(&mut state);
            state.clone()
        };
        (self.told)(&state);
    }

    /// What the wallet holds may have changed: the view asks again, and a
    /// round follows at once, finishing what the change started.
    fn changed(&self) {
        self.update(|state| state.revision += 1);
        self.wake();
    }

    fn tor_client(&self) -> Result<Arc<TorClient>, Failure> {
        let mut tor = lock(&self.tor);
        if let Some(tor) = tor.as_ref() {
            return Ok(tor.clone());
        }
        let dir = self.dir.join("tor").display().to_string();
        let made = TorClient::new(dir, None).map_err(failure)?;
        *tor = Some(made.clone());
        Ok(made)
    }

    /// The chain source of `settings` for `network`, through Tor if
    /// `tor`: none if none is named and the network has no default.
    fn chain_of(
        &self,
        settings: &Settings,
        network: Network,
        tor: Option<&TorClient>,
    ) -> Result<Option<Arc<Chain>>, Failure> {
        let url = match settings.chain.as_deref() {
            Some(url) => url,
            None => match default_source(network) {
                Some(url) => url,
                None => return Ok(None),
            },
        };
        let mut source: Source = url.parse().map_err(|e| invalid(format!("{e:#}")))?;
        if let Some(tor) = tor {
            let proxy = tor.proxy().map_err(failure)?;
            source = source
                .through(&proxy)
                .map_err(|e| invalid(format!("{e:#}")))?;
        }
        let chain = Chain::new(source).map_err(|e| invalid(format!("{e:#}")))?;
        Ok(Some(Arc::new(chain)))
    }

    /// Open the wallet in the directory as its settings say.
    fn reopen(&self) -> Result<(), Failure> {
        let settings = read_settings(&self.dir)?;
        let tor = match settings.tor {
            true => Some(self.tor_client()?),
            false => None,
        };
        let dir = self.dir.display().to_string();
        let wallet = Wallet::open(dir, tor.clone()).map_err(failure)?;
        let network = wallet.network();
        testing_only(network)?;
        let chain = self.chain_of(&settings, network, tor.as_deref())?;
        self.install(wallet, chain, settings.tor, false);
        Ok(())
    }

    fn install(&self, wallet: Arc<Wallet>, chain: Option<Arc<Chain>>, tor: bool, checked: bool) {
        let network = wallet.network();
        let shown = chain.as_ref().map(|c| c.shown());
        *lock(&self.open) = Some(Arc::new(Open {
            wallet,
            chain,
            checked: Mutex::new(checked),
        }));
        *lock(&self.learned) = None;
        self.update(|state| {
            state.open = true;
            state.network = Some(network);
            state.chain = shown;
            state.tor = tor;
            state.scan = None;
            state.incoming.clear();
            state.problem = None;
        });
        self.changed();
    }

    /// A wallet made, or restored from its words, and opened.
    fn make(&self, making: Making) -> Result<(), Failure> {
        let _held = self.hold();
        let dir = self.dir.display().to_string();
        if self.current().is_some() || wallet_exists(dir.clone()) {
            return Err(invalid("a wallet is here already"));
        }
        testing_only(making.network)?;
        let settings = Settings {
            chain: making.chain.filter(|c| !c.trim().is_empty()),
            tor: making.tor,
        };
        let tor = match settings.tor {
            true => Some(self.tor_client()?),
            false => None,
        };
        let chain = self.chain_of(&settings, making.network, tor.as_deref())?;
        // Made at the chain's height, looked for from there on: a chain
        // that does not answer would have it look from the first block.
        let height = match &chain {
            Some(chain) => {
                chain
                    .serves(making.network)
                    .map_err(|e| unavailable(e.to_string()))?;
                Some(chain.height().map_err(|e| unavailable(e.to_string()))?)
            }
            None => None,
        };
        write_settings(&self.dir, &settings)?;
        let wallet = match making.words {
            Some(words) => Wallet::from_phrase(dir, words, making.network, making.birthday, tor),
            None => Wallet::create(dir, making.network, height.unwrap_or(0), tor),
        }
        .map_err(failure)?;
        self.install(wallet, chain, settings.tor, true);
        Ok(())
    }

    /// The settings changed, and the wallet opened again as they say.
    fn change(&self, changing: Changing) -> Result<(), Failure> {
        let _held = self.hold();
        let open = self
            .current()
            .ok_or_else(|| invalid("there is no wallet yet"))?;
        let network = open.wallet.network();
        let mut settings = read_settings(&self.dir)?;
        if let Some(chain) = changing.chain {
            settings.chain = Some(chain).filter(|c| !c.trim().is_empty());
        }
        if let Some(tor) = changing.tor {
            settings.tor = tor;
        }
        let tor = match settings.tor {
            true => Some(self.tor_client()?),
            false => None,
        };
        let chain = self.chain_of(&settings, network, tor.as_deref())?;
        if let Some(chain) = &chain {
            chain
                .serves(network)
                .map_err(|e| unavailable(e.to_string()))?;
        }
        write_settings(&self.dir, &settings)?;
        let wallet = Wallet::open(self.dir.display().to_string(), tor).map_err(failure)?;
        drop(open);
        self.install(wallet, chain, settings.tor, true);
        Ok(())
    }

    fn wallet_call(&self, method: &str, args: Value) -> Result<Value, Failure> {
        let open = self
            .current()
            .ok_or_else(|| invalid("there is no wallet yet"))?;
        let w = &open.wallet;
        let chain = || -> Result<Arc<dyn ChainSource>, LicashError> {
            match &open.chain {
                Some(chain) => Ok(chain.clone()),
                None => Err(LicashError::Invalid {
                    reason: "no chain source: name one in the settings".into(),
                }),
            }
        };
        // Each call: whether it changes what the wallet holds (one at a
        // time then, and a round after), its arguments, and the wallet's.
        macro_rules! calls {
            ($( $name:literal $changes:literal ( $($arg:ident : $ty:ty),* ) => $body:expr ; )*) => {
                match method {
                    $( $name => {
                        #[derive(Deserialize)]
                        #[serde(deny_unknown_fields)]
                        struct Args { $($arg: $ty),* }
                        let Args { $($arg),* } = args_of(args)?;
                        let held = $changes.then(|| self.hold());
                        let answered = $body.map_err(failure)?;
                        drop(held);
                        if $changes {
                            self.changed();
                        }
                        answer(answered)
                    } )*
                    other => Err(invalid(format!("no call {other}"))),
                }
            };
        }
        calls! {
            "words" false () => w.backup_phrase();
            "hubs" false () => w.hubs();
            "add_hub" true (url: String) => w.add_hub(url);
            "relearn_hub" true (url: String) => w.relearn_hub(url);
            "discover_hubs" false () => w.discover_hubs();
            "find_hubs" false (relays: Vec<String>) => w.find_hubs(relays);
            "balance" false () => w.balance();
            "history" false () => w.history();
            "details" false (kind: Kind, id: String) => w.details(kind, id);
            "payment_code" false (amount_msat: Option<u64>) => w.payment_code(amount_msat);
            "bitcoin_code" true (amount: Option<u64>) => w.bitcoin_code(amount);
            "bitcoin_address" false () => w.bitcoin_address();
            "scanned" false (text: String) => w.scanned(text);
            "invoice_quote" false (text: String) => w.invoice_quote(text);
            "invoice_offers" false (text: String) => w.invoice_offers(text);
            "pay_invoice_via" true (
                text: String,
                hub: String,
                provider: String,
                max_fee_msat: u64,
                lock_fee_msat: u64
            ) => w.pay_invoice_via(text, hub, provider, max_fee_msat, lock_fee_msat);
            "ask_invoice" false (amount_msat: u64, memo: Option<String>) =>
                w.ask_invoice(amount_msat, memo);
            "ask_invoice_for" false (invoiced_msat: u64, memo: Option<String>) =>
                w.ask_invoice_for(invoiced_msat, memo);
            "follow_invoice" false (hash: String) => w.follow_invoice(hash);
            "lnurl_pay" false (text: String) => w.lnurl_pay(text);
            "lnurl_invoice" false (pay: LnurlPay, amount_msat: u64) =>
                w.lnurl_invoice(pay, amount_msat);
            "pay_quote" false (code: String, amount_msat: Option<u64>) =>
                w.pay_quote(code, amount_msat);
            "pay_offers" false (code: String, amount_msat: Option<u64>) =>
                w.pay_offers(code, amount_msat);
            "choose_pay_offer" false (code: String, amount_msat: Option<u64>, provider: String) =>
                w.choose_pay_offer(code, amount_msat, provider);
            "pay" true (
                code: String,
                amount_msat: Option<u64>,
                note: Option<String>,
                share: Option<u32>
            ) => w.clone().pay_now(code, amount_msat, note, share);
            "receive" true (payment: String, trust: bool) => w.receive(payment, trust);
            "collect" true () => w.clone().collect_now();
            "move_to_licash" true () => chain().and_then(|c| w.move_to_licash(c));
            "move_largest_to_licash" true () => chain().and_then(|c| w.move_largest_to_licash(c));
            "payout_quote" false (address: String, amount: Option<u64>, hub: Option<String>) =>
                w.payout_quote(address, amount, hub);
            "payout_offers" false (address: String, amount: Option<u64>, hub: Option<String>) =>
                w.payout_offers(address, amount, hub);
            "pay_out" true (quote: PayoutQuote) => w.pay_out(quote);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
