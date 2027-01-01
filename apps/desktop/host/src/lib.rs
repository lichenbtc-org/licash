//! The Licash desktop wallet's host: the mobile apps' wallet
//! ([`licash_mobile::Wallet`]) in a directory of its own, its rounds, and
//! the calls the shared web view makes of it, by name with JSON arguments
//! ([`Host::call`]). What the view shows of the host ([`State`]) is pushed
//! to it as it changes.
//!
//! For test networks only: a wallet of Bitcoin's is neither made nor
//! opened. Bitcoin is read from an Esplora server or a node, trusted for
//! the chain ([`Chain`]), through Tor if the wallet goes through it.

mod backups;
mod chain;
mod connections;
mod folder_backup;
mod hub_backups;
mod keeping;
mod log;
mod rounds;

pub use licash_wallet::progress;

use backups::NotInstalled;
pub use backups::{Bundle, Prepared, Staged};
pub use chain::{default_source, profile_of, Chain};
pub use connections::{Connection, Kind as ConnectionKind, Reach};
pub use folder_backup::{FolderBackup, READ_ENTRIES_MOST};
pub use keeping::Storage;
pub use log::Log;

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak},
    time::{Duration, Instant},
};

use licash_blockdn::Named;
use licash_chain_client::Source;
use licash_mobile::{
    bearers, upgrade_summary, wallet_exists, Activity, AppTerms, BearerScan, ChainSource, Contract,
    ContractRange, ContractTerms, DisputeTrial, DustPlace, Fees, Kind, LicashError, LnurlPay,
    MoveQuote, Network, PayoutQuote, Scan, TopUpRules, TorClient, UpgradeSummary, Wallet,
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
    /// Where the vaults being protected stand on leaving, as the last round
    /// found (`ContractExit`s): the user's consent says what it did.
    pub exits: Vec<Value>,
    /// Why the last round, or the opening, fell short.
    pub problem: Option<String>,
    /// What a wallet of a build before value notes holds, when it is the
    /// reason the wallet did not open: the view offers to keep its coins
    /// and give its notes up (`give_up_notes`).
    pub upgrade: Option<UpgradeSummary>,
    /// How each connection stands, as the last rounds found: Bitcoin, the
    /// hubs, the mailbox's relays, Tor if on.
    pub connections: Vec<connections::Connection>,
    /// Whether a refresh was asked and the round it asks for is not over.
    pub checking: bool,
    /// Counted up whenever what the wallet holds may have changed: the
    /// view then asks again for what it shows.
    pub revision: u64,
    /// Automatic backups to a folder the person chose: none unless chosen.
    pub backup: Option<FolderBackup>,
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
    /// The block-dn server compact block filters are read from (Android's
    /// `cdn`), when the chain source is an Esplora: absent, as in the
    /// settings of a wallet of an earlier version, the network's own
    /// ([`licash_blockdn::default_source`]); empty, none; else its URL. One
    /// that cannot be reached is not used: blocks are read whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    cdn: Option<String>,
    /// Whether the wallet was made here and its recovery words never shown
    /// since: Home suggests saving them (the Android app's `wordsDue`).
    /// Absent, as in the settings of a wallet of an earlier version, or of
    /// one restored: not due, and nothing is suggested.
    words_due: bool,
    /// The folder automatic backups are written to (`folder_backup.rs`), and
    /// when one was last written, in ms. Absent, as in the settings of a
    /// wallet of an earlier version: off, and nothing is written anywhere
    /// until the person chooses a folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    backup_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup_at: Option<u64>,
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
    /// Itself, for what a call carries on after it answered ([`Host::open_early`]).
    this: Weak<Host>,
    dir: PathBuf,
    _lock: File,
    open: Mutex<Option<Arc<Open>>>,
    /// Held by each call that changes what the wallet holds, and by each
    /// step of a round, as the Android app's: one at a time.
    busy: Mutex<()>,
    /// Held by a look into the bearer notes waiting, which asks their hubs
    /// without holding `busy`, and by a take of one, so that the take waits
    /// for the look rather than fail as the note being taken.
    bearing: Mutex<()>,
    /// The Tor client, made the first time Tor is turned on, kept since.
    tor: Mutex<Option<Arc<TorClient>>>,
    state: Mutex<State>,
    told: Box<dyn Fn(&State) + Send + Sync>,
    /// Set to start the next round at once.
    wake: (Mutex<bool>, Condvar),
    stopped: std::sync::atomic::AtomicBool,
    /// When the hubs were last asked what they serve.
    learned: Mutex<Option<Instant>>,
    /// When a round last asked the hubs whether the bearer notes waiting were taken.
    bearers_looked: Mutex<Option<Instant>>,
    /// How many such looks in a row no hub answered.
    bearers_unanswered: Mutex<u32>,
    /// How the hubs, the relays and Bitcoin answered the last rounds.
    health: Mutex<connections::Health>,
    /// How many refreshes were asked: a round that began before the last
    /// one does not end the checking.
    refreshes: std::sync::atomic::AtomicU64,
    /// What the rounds start on threads of their own ([`rounds::Background`]).
    background: Mutex<rounds::Background>,
    /// When the wallet changed and a backup to the chosen folder was last
    /// tried; held while one is made.
    backup_clock: Mutex<folder_backup::Clock>,
    /// What the app logged, for the Settings page and its export.
    log: Arc<Log>,
    /// The frames of an animated bearer QR code read so far
    /// (`bearer_scan`): the view cannot hold the reader itself.
    bearer_scan: BearerScan,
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

/// What the app's window must ask the person, in a dialog the page cannot
/// reach, before the call is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Confirmation {
    /// The dialog's title, a question.
    pub title: &'static str,
    /// One sentence on what the call hands over.
    pub body: &'static str,
}

/// The confirmation the call `method` needs before the app forwards it, if
/// any: those that read the seed phrase or the whole wallet's state, which
/// a script in the page must not be able to take silently. The view calls
/// them only from a person's press.
pub fn confirmation(method: &str) -> Option<Confirmation> {
    match method {
        "words" => Some(Confirmation {
            title: "Show your recovery words?",
            body: "Anyone who sees your recovery words can take your money.",
        }),
        "export_state_bundle" => Some(Confirmation {
            title: "Export your wallet's full state?",
            body: "The export is not encrypted, and anyone who gets it can take your money.",
        }),
        _ => None,
    }
}

/// The failure of a call whose confirmation the person declined.
pub fn declined() -> Failure {
    invalid("declined in the confirmation")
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

/// The relays asked, then the network's default ones (for Tor, its
/// onion services), as the Android app always looks on them: a wallet
/// whose hubs name no relay still finds hubs and bridges.
fn with_default_relays(w: &Wallet, mut relays: Vec<String>) -> Vec<String> {
    for relay in licash_mobile::default_relays(w.network(), w.tor()) {
        if !relays.contains(&relay) {
            relays.push(relay);
        }
    }
    relays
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
    /// The recovery words of the wallet restored.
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

/// What `bearer_scan` and `bearer_frames` are asked: a text, scanned or a
/// bearer note's.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    text: String,
}

/// What `start_backups` is asked: the folder chosen, as a path.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    path: String,
}

/// What `from_state_bundle` is asked: the bundle `export_state_bundle`
/// answered (base64), and the chain and Tor as `create` takes them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundled {
    bundle: String,
    #[serde(default)]
    chain: Option<String>,
    #[serde(default)]
    tor: bool,
}

/// What `from_backup` is asked: the wallet's words and network, the files
/// of its backup folder as `prepare_backup` answered them, the generation
/// `find_backup` found, and the chain and Tor as `create` takes them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Backed {
    phrase: String,
    network: Network,
    files: Vec<Staged>,
    generation: u64,
    #[serde(default)]
    chain: Option<String>,
    #[serde(default)]
    tor: bool,
}

/// What `find_backup` is asked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finding {
    phrase: String,
    network: Network,
    files: Vec<Staged>,
}

/// What `delete_wallet` is asked: the word typed to confirm.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Deleting {
    confirm: String,
}

/// The days of exit margin the Android app starts with, in blocks (144 a
/// day on every network).
const DEFAULT_EXIT_MARGIN: u32 = 14 * 144;

/// `value` as the wallet's own type, for the arguments the mobile core
/// takes of types it does not export.
fn read<T: DeserializeOwned>(value: Value) -> Result<T, LicashError> {
    serde_json::from_value(value).map_err(|e| LicashError::Invalid {
        reason: format!("arguments: {e}"),
    })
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
    /// "default" for the network's own block server, a URL, or empty for none.
    #[serde(default)]
    cdn: Option<String>,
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
        let log = Arc::new(Log::in_dir(&dir));
        Self::with_log(dir, told, log)
    }

    /// [`Host::new`] with the `log` the app's tracing writes to, which it
    /// made in `dir` ([`Log::in_dir`]) before the host, to miss none of what
    /// the host logs as it opens.
    pub fn with_log(
        dir: impl Into<PathBuf>,
        told: impl Fn(&State) + Send + Sync + 'static,
        log: Arc<Log>,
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
        let host = Arc::new_cyclic(|this| Self {
            this: this.clone(),
            dir,
            _lock: lock,
            open: Mutex::default(),
            busy: Mutex::default(),
            bearing: Mutex::default(),
            tor: Mutex::default(),
            state: Mutex::default(),
            told: Box::new(told),
            wake: (Mutex::new(false), Condvar::new()),
            bearer_scan: BearerScan::new(),
            stopped: Default::default(),
            learned: Mutex::default(),
            bearers_looked: Mutex::default(),
            bearers_unanswered: Mutex::default(),
            health: Mutex::default(),
            refreshes: Default::default(),
            background: Mutex::default(),
            backup_clock: Mutex::default(),
            log,
        });
        if wallet_exists(host.dir.display().to_string()) {
            if let Err(e) = host.reopen() {
                let message = e["message"].as_str().unwrap_or_default().to_owned();
                let upgrade = upgrade_summary(host.dir.display().to_string())
                    .ok()
                    .flatten();
                host.update(|state| {
                    state.problem = Some(message);
                    state.upgrade = upgrade;
                });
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
                let changing: Changing = args_of(args)?;
                // Nothing asked: the state as it is, as the view reads what the
                // settings hold, the wallet not opened again.
                if changing.chain.is_some() || changing.tor.is_some() || changing.cdn.is_some() {
                    self.change(changing)?;
                }
                // With the block server the settings name, as the field reads
                // it: "default", empty for none, or its URL.
                let mut said = answer(self.state())?;
                said["cdn"] = self.block_server().into();
                Ok(said)
            }
            "wake" => {
                self.wake();
                answer(())
            }
            // Asked from a connection's retry or the sheet's refresh: the
            // hubs are asked what they serve in a round now, not in ten minutes.
            "refresh" => {
                self.refresh();
                answer(())
            }
            "from_state_bundle" => {
                let bundled: Bundled = args_of(args)?;
                self.make_from(bundled.chain, bundled.tor, |host| {
                    host.install_bundle(&bundled.bundle)
                })?;
                answer(self.state())
            }
            // The most bytes of a backup's file, and of a state bundle.
            "backup_file_most" => answer(licash_mobile::backup_file_most()),
            "state_bundle_most" => answer(licash_mobile::state_bundle_most()),
            "find_backup" => {
                let Finding {
                    phrase,
                    network,
                    files,
                } = args_of(args)?;
                answer(self.find_backup(phrase, network, files).map_err(failure)?)
            }
            "from_backup" => {
                let backed: Backed = args_of(args)?;
                self.make_from(backed.chain, backed.tor, |host| {
                    host.install_backup(
                        backed.phrase,
                        backed.network,
                        backed.files,
                        backed.generation,
                    )
                })?;
                answer(self.state())
            }
            // Bearer notes' animated QR codes: no wallet needed to read or
            // show their frames.
            "bearer_scan" => {
                let Text { text } = args_of(args)?;
                answer(self.bearer_scan.read(text))
            }
            "bearer_scan_reset" => {
                self.bearer_scan.reset();
                answer(())
            }
            "bearer_frames" => {
                let Text { text } = args_of(args)?;
                answer(bearers::bearer_frames(text).map_err(failure)?)
            }
            "bearer_frame_ms" => answer(bearers::bearer_frame_ms()),
            "tor_status" => answer(lock(&self.tor).as_ref().map(|tor| tor.status())),
            // Settings' About and Advanced: what the host keeps, its log, a
            // wallet deleted, Tor started afresh.
            // Automatic backups to a folder the person chose, as Android's
            // Settings: the folder is named by the app (its own dialog).
            "start_backups" => {
                let Folder { path } = args_of(args)?;
                self.start_backups(&path)?;
                answer(self.state())
            }
            "backup_again" => {
                self.backup_again()?;
                answer(self.state())
            }
            "stop_backups" => {
                self.stop_backups()?;
                answer(self.state())
            }
            // Restoring from the automatic backup's folder (Android's "Find
            // backup"): the app's own dialog names the folder, and only
            // backup files in it (and a wallet's own folder in it) are read.
            "read_backup_folder" => {
                let Folder { path } = args_of(args)?;
                answer(folder_backup::read_folder(std::path::Path::new(&path)).map_err(invalid)?)
            }
            "storage" => answer(self.storage()),
            "logs" => answer(self.recent_logs()),
            "export_logs" => answer(self.export_logs()),
            "reset_tor" => {
                self.reset_tor()?;
                answer(self.state())
            }
            "give_up_notes" => answer(json!({ "aside": self.give_up_notes()? })),
            "delete_wallet" => {
                let Deleting { confirm } = args_of(args)?;
                self.delete_wallet(&confirm)?;
                answer(self.state())
            }
            _ => self.wallet_call(method, args),
        }
    }

    /// Start the next round now.
    pub fn wake(&self) {
        *lock(&self.wake.0) = true;
        self.wake.1.notify_all();
    }

    /// Start a round now that asks the hubs again, `state.checking` until
    /// it is over.
    pub fn refresh(&self) {
        self.refreshes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *lock(&self.learned) = None;
        self.update(|state| state.checking = true);
        self.wake();
    }

    fn current(&self) -> Option<Arc<Open>> {
        lock(&self.open).clone()
    }

    fn hold(&self) -> MutexGuard<'_, ()> {
        self.busy.try_lock().unwrap_or_else(|_| {
            progress::stage("Waiting for the wallet");
            lock(&self.busy)
        })
    }

    fn hold_bearers(&self) -> MutexGuard<'_, ()> {
        self.bearing.try_lock().unwrap_or_else(|_| {
            progress::stage("Waiting for the wallet");
            lock(&self.bearing)
        })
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
        // A block server beside an Esplora, the network's own unless the
        // settings name another or none: one that cannot be reached is no
        // loss, the blocks are then read whole.
        let profile = profile_of(network);
        let named = settings.cdn.as_deref().and_then(|c| Named::parse(c).ok());
        if let Some(base) = licash_blockdn::source(profile, named.as_ref(), None) {
            if let Ok(beside) = source.clone().with_blockdn(&base, profile) {
                source = beside;
            }
        }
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
        let settings = read_settings(&self.dir).ok();
        let backup = settings.as_ref().and_then(folder_backup::chosen);
        let shown = chain.as_ref().map(|c| c.shown());
        *lock(&self.open) = Some(Arc::new(Open {
            wallet,
            chain,
            checked: Mutex::new(checked),
        }));
        *lock(&self.learned) = None;
        *lock(&self.health) = Default::default();
        *lock(&self.background) = Default::default();
        *lock(&self.backup_clock) = Default::default();
        self.update(|state| {
            state.backup = backup;
            state.open = true;
            state.connections.clear();
            state.checking = false;
            state.network = Some(network);
            state.chain = shown;
            state.tor = tor;
            state.scan = None;
            state.incoming.clear();
            state.exits.clear();
            state.problem = None;
            state.upgrade = None;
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
            words_due: making.words.is_none(),
            ..Settings::default()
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

    /// A wallet restored by `install`, and opened: refused when one is
    /// here, the settings written first as for `make`, and removed again
    /// if nothing was installed.
    fn make_from(
        &self,
        chain: Option<String>,
        tor: bool,
        install: impl FnOnce(&Self) -> Result<(), NotInstalled>,
    ) -> Result<(), Failure> {
        let _held = self.hold();
        if self.current().is_some() || wallet_exists(self.dir.display().to_string()) {
            return Err(invalid("a wallet is here already"));
        }
        let settings = Settings {
            chain: chain.filter(|c| !c.trim().is_empty()),
            tor,
            words_due: false,
            ..Settings::default()
        };
        write_settings(&self.dir, &settings)?;
        if let Err(NotInstalled { error, partial }) = install(self) {
            // Kept if files of the wallet are here: they are not to be
            // opened without the settings that go with them.
            if !partial {
                let _ = std::fs::remove_file(settings_file(&self.dir));
            }
            return Err(failure(error));
        }
        self.reopen()
    }

    /// The recovery words, which once shown are no longer due to be saved (held, as the settings are written).
    fn words(&self, w: &Wallet) -> Result<String, LicashError> {
        let words = w.backup_phrase()?;
        // Kept as shown if the settings cannot be written: it is asked again, not lost.
        if let Ok(mut settings) = read_settings(&self.dir) {
            if settings.words_due {
                settings.words_due = false;
                let _ = write_settings(&self.dir, &settings);
            }
        }
        Ok(words)
    }

    /// Whether the wallet was made here and its words never shown since.
    fn words_due(&self) -> bool {
        read_settings(&self.dir).is_ok_and(|settings| settings.words_due)
    }

    /// The days of margin the wallet leaves itself before a vault's end:
    /// as the exit consent says, else the usual.
    fn exit_margin(&self, w: &Wallet) -> Result<u32, LicashError> {
        Ok(w.exit_consent()?
            .map_or(DEFAULT_EXIT_MARGIN, |consent| consent.exit_margin))
    }

    /// What a long call that changes what the wallet holds without holding
    /// it answered: the view asks again after, answered or not.
    fn settled<T>(&self, answered: Result<T, LicashError>) -> Result<T, LicashError> {
        self.changed();
        answered
    }

    /// Open a vault, which takes minutes, without holding its call: `run`
    /// opens it on a thread, and the call answers with its record once it
    /// is in the wallet's file (`seen` lists the records), or with why `run`
    /// failed before that. What `run` does after goes on, its progress in
    /// the records of `contracts` as the driver steps, and its failure as
    /// the driver records it. One at a time, and none while the rounds carry
    /// on with the vaults: the opening would wait on them with nothing in
    /// the file to answer with.
    fn open_early(
        &self,
        seen: impl Fn() -> Result<Vec<Contract>, LicashError>,
        run: impl FnOnce() -> Result<Contract, LicashError> + Send + 'static,
    ) -> Result<Contract, LicashError> {
        let known: Vec<String> = seen()?.into_iter().map(|c| c.id).collect();
        {
            let mut background = lock(&self.background);
            if background.contracting {
                return Err(LicashError::Invalid {
                    reason: "a contract is being opened or carried on: wait for it".into(),
                });
            }
            background.contracting = true;
        }
        let (sender, receiver) = mpsc::channel();
        /// Frees the vaults' driving when the opening ends, even by a panic.
        struct Driving(Weak<Host>);
        impl Drop for Driving {
            fn drop(&mut self) {
                if let Some(host) = self.0.upgrade() {
                    lock(&host.background).contracting = false;
                    host.changed();
                }
            }
        }
        let driving = Driving(self.this.clone());
        std::thread::spawn(move || {
            let _driving = driving;
            let _ = sender.send(run());
        });
        let answered = loop {
            match receiver.recv_timeout(OPENING_LOOK) {
                Ok(opened) => break opened,
                Err(mpsc::RecvTimeoutError::Timeout) => match seen() {
                    Ok(all) => {
                        if let Some(found) = all.into_iter().find(|c| !known.contains(&c.id)) {
                            break Ok(found);
                        }
                    }
                    Err(e) => break Err(e),
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(LicashError::Failed {
                        reason: "the opening stopped".into(),
                    });
                }
            }
        };
        self.settled(answered)
    }

    /// The block server the settings name, as the field says it: "default"
    /// (nothing kept, as in the settings of an earlier version), empty for
    /// none, or its URL.
    fn block_server(&self) -> String {
        let kept = read_settings(&self.dir).ok().and_then(|s| s.cdn);
        kept.and_then(|c| Named::parse(&c).ok())
            .map_or_else(|| "default".into(), |named| named.shown())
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
        if let Some(cdn) = changing.cdn {
            settings.cdn = Named::parse(&cdn).map_err(invalid)?.kept();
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
            // Changing: once shown they are no longer due, and the view asks again.
            "words" true () => self.words(w);
            "words_due" false () => Ok::<_, LicashError>(self.words_due());
            // Not of a wallet made before the words were 12.
            "has_words" false () => w.has_words();
            // The web wallet learns its birthday after the words were shown and
            // asks once to write it down. The desktop knows it when the wallet
            // is made (the chain's height, from the source it names or its
            // network's default) and its words sheet shows it: never due, and
            // noting it is nothing. The same calls, so the view asks either.
            "birthday_due" false () => Ok::<_, LicashError>(false);
            "birthday_noted" false () => Ok::<_, LicashError>(());
            "hubs" false () => w.hubs();
            "add_hub" true (url: String) => w.add_hub(url);
            "remove_hub" true (url: String) => w.remove_hub(url);
            "relearn_hub" true (url: String) => w.relearn_hub(url);
            "hub_ways" false (url: String) => w.hub_ways(url);
            "discover_hubs" false () => w.discover_hubs();
            "find_hubs" false (relays: Vec<String>) => w.find_hubs(with_default_relays(w, relays));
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
            "pay_all_quote" false (code: String) => w.pay_all_quote(code);
            "pay_offers" false (code: String, amount_msat: Option<u64>) =>
                w.pay_offers(code, amount_msat);
            "choose_pay_offer" false (code: String, amount_msat: Option<u64>, provider: String) =>
                w.choose_pay_offer(code, amount_msat, provider);
            "pay" true (
                code: String,
                amount_msat: Option<u64>,
                note: Option<String>,
                share: Option<u32>,
                max_fee_msat: u64
            ) => w.clone().pay_now(code, amount_msat, note, share, max_fee_msat);
            "receive" true (payment: String, trust: bool) => w.receive(payment, trust);
            "quote_bearer" false (hub: Option<String>, amount_msat: u64) =>
                w.quote_bearer(hub, amount_msat);
            "make_bearer" true (hub: Option<String>, amount_msat: u64) =>
                w.make_bearer(hub, amount_msat);
            "take_bearer" true (text: String, trust: bool) => {
                let _bearing = self.hold_bearers();
                w.take_bearer(text, trust)
            };
            "recover_bearer" true (id: String) => {
                let _bearing = self.hold_bearers();
                w.recover_bearer(id)
            };
            "receipt_action" true (request: String) => w.receipt_action(request);
            "bearer_drop" true (id: String) => w.bearer_drop(id);
            "open_bearer_drop" true (text: String) => w.open_bearer_drop(text);
            "bearers" false () => w.bearers();
            // Not holding the wallet: the hubs take seconds to answer over Tor.
            "check_bearers" false () => {
                let _bearing = self.hold_bearers();
                w.check_bearers().inspect(|_| self.changed())
            };
            "collect" true () => w.clone().collect_now();
            "move_to_licash" true () => chain().and_then(|c| w.move_to_licash(c));
            "move_largest_to_licash" true () => chain().and_then(|c| w.move_largest_to_licash(c));
            "move_coin_to_licash" true (coin: String, hub: Option<String>) =>
                chain().and_then(|c| w.move_coin_to_licash(c, coin, hub));
            "move_coin_fee" false (coin: String, hub: Option<String>) =>
                chain().and_then(|c| w.move_coin_fee(c, coin, hub));
            // A send or a deposit's refund in no block yet, made again at a
            // higher rate: what it costs, and doing it at the rate quoted.
            "speed_up_quote" false (id: String) => chain().and_then(|c| w.speed_up_quote(c, id));
            "speed_up" true (id: String, fee_rate: f64) =>
                chain().and_then(|c| w.speed_up(c, id, fee_rate));
            // One coin on Bitcoin sent whole to an address, no hub asked: the
            // coins free to send, what sending one costs, and the send. A
            // send not broadcast answers `sent: false` and goes out again
            // with the scans.
            "sendable_coins" false () => w.sendable_coins();
            "coin_send_quote" false (coin: String, to: String) =>
                chain().and_then(|c| w.coin_send_quote(c, coin, to));
            "send_coin" true (coin: String, to: String, fee_rate: f64) =>
                chain().and_then(|c| w.send_coin(c, coin, to, fee_rate));
            "payout_quote" false (address: String, amount: Option<u64>, hub: Option<String>) =>
                w.payout_quote(address, amount, hub);
            "payout_offers" false (address: String, amount: Option<u64>, hub: Option<String>) =>
                w.payout_offers(address, amount, hub);
            "payout_range" false (address: String, hub: Option<String>) =>
                w.payout_range(address, hub);
            "pay_out" true (quote: PayoutQuote) => w.pay_out(quote);

            // Everyday: contacts, what the wallet holds and has done, hubs'
            // fees, notes' shape, where it looks from.
            "contacts" false () => w.contacts();
            "contacts_of" false (lines: Vec<Activity>) => w.contacts_of(lines);
            "contact_of" false (code: String) => w.contact_of(code);
            "save_contact" true (name: String, code: String) => w.save_contact(name, code);
            "remove_contact" true (name: String) => w.remove_contact(name);
            "stats" false () => chain().and_then(|c| w.stats(c));
            "balance_over" false (instants: Vec<i64>) =>
                chain().and_then(|c| w.balance_over(instants, c));
            "balance_samples" false () => w.balance_samples();
            "holdings" false () => w.holdings();
            "visited" false () => w.visited();
            "notes" false () => w.notes();
            "notes_of" false (kind: Kind, id: String) => w.notes_of(kind, id);
            "hub_says" false (url: String) => w.hub_says(url);
            "hub_resting_ms" false (url: String) => Ok::<_, LicashError>(w.hub_resting_ms(url));
            "hub_answers_ms" false (url: String) => Ok::<_, LicashError>(w.hub_answers_ms(url));
            "unfreeze_hub" true (hub: String) => w.unfreeze_hub(hub);
            "export_hub" true (hub: String, code: String) => w.export_hub(hub, code);
            "exported_hubs" false () => w.exported_hubs();
            "fees_raised" false () => w.fees_raised();
            "approve_fees" true (hub: String, charged: Fees) => w.approve_fees(hub, charged);
            "pay_fee" false (code: String, amount_msat: Option<u64>) =>
                w.pay_fee(code, amount_msat);
            "birthday" false () => Ok::<_, LicashError>(w.birthday());
            "rescan_chain" true () => chain().and_then(|c| w.rescan_chain(c));
            "donation_address" false () => w.donation_address();
            "keep_donation_address" true (lnurl: String) => w.keep_donation_address(lnurl);
            "buy_donation_address" true (lnurl: String, max_fee_msat: u64) =>
                w.buy_donation_address(lnurl, max_fee_msat);
            "handover" false (id: String) => w.handover(id);
            "codes" false () => w.codes();
            "add_code" true (label: String) => w.add_code(label);
            "extra_code" false (index: u32, amount_msat: Option<u64>) =>
                w.extra_code(index, amount_msat);
            "ask_code_invoice_for" false (index: u32, invoiced_msat: u64, memo: Option<String>) =>
                w.ask_code_invoice_for(index, invoiced_msat, memo);
            "follow_code_invoice" false (index: u32, hash: String) =>
                w.follow_code_invoice(index, hash);
            "silent_address" false () => Ok::<_, LicashError>(w.silent_address());
            "on_their_way" false () => w.on_their_way();
            "mailbox_full" false () => Ok::<_, LicashError>(w.mailbox_full());
            "move_offers" false (from: String, to: String, amount_msat: Option<u64>) =>
                w.move_offers(from, to, amount_msat);
            "move_notes" true (offers: Vec<MoveQuote>) => w.move_notes(offers);
            "provider_takes_lightning" false () => w.provider_takes_lightning();

            // Vaults (contracts). The long ones, which download for minutes,
            // do not hold the wallet: the wallet serializes them itself.
            "contracts" false () => w.contracts();
            "contract_quote" false (hub: String) => w.contract_quote(hub);
            "contract_offer" false () => w.contract_offer();
            // How a hub prices a contract of the terms a range lets the wallet
            // choose: the core's own arithmetic (the apps' sheets choosing
            // them size a contract with these), pure, so asked as often as
            // the terms change.
            "contract_room" false (terms: ContractTerms) =>
                Ok::<_, LicashError>(licash_mobile::contract_room(terms));
            "contract_price" false (range: ContractRange, cap: u64, blocks: u32, funded: u64) =>
                Ok::<_, LicashError>(licash_mobile::contract_price(range, cap, blocks, funded));
            "contract_fee" false (range: ContractRange, cap: u64, blocks: u32, funded: u64) =>
                Ok::<_, LicashError>(licash_mobile::contract_fee(range, cap, blocks, funded));
            "contract_cap_at_least" false (range: ContractRange, sat: u64) =>
                Ok::<_, LicashError>(licash_mobile::contract_cap_at_least(range, sat));
            "contract_max_cap" false (range: ContractRange, coin: u64) =>
                Ok::<_, LicashError>(licash_mobile::contract_max_cap(range, coin));
            "contract_fit" false (
                range: ContractRange,
                blocks: u32,
                coin: u64,
                least_cap: u64,
                inbound: u64,
                dust: u64
            ) => Ok::<_, LicashError>(licash_mobile::contract_fit(
                range, blocks, coin, least_cap, inbound, dust
            ));
            // Answered once the opening is in the wallet's file, the rest of
            // it going on ([`Host::open_early`]).
            "open_contract" false (hub: String, blocks: Option<u32>, max_price: Option<u64>) =>
                chain().and_then(|c| {
                    let driver = w.clone();
                    self.open_early(
                        || w.contracts(),
                        move || driver.open_contract(c, hub, blocks, max_price),
                    )
                });
            "open_chosen_contract" false (
                hub: String,
                cap: u64,
                blocks: u32,
                max_price: u64,
                coin: Option<String>
            ) => chain().and_then(|c| {
                let driver = w.clone();
                self.open_early(
                    || w.contracts(),
                    move || driver.open_chosen_contract(c, hub, cap, blocks, max_price, coin),
                )
            });
            "paid_contract_quote" false (
                hub: String,
                from: Option<String>,
                cap: Option<u64>,
                blocks: Option<u32>,
                worth: Option<u64>
            ) => w.paid_contract_quote(hub, from, cap, blocks, worth);
            // The quote as `paid_contract_quote` answered it.
            "open_paid_contract" false (quote: Value) =>
                self.settled(read(quote).and_then(|q| w.open_paid_contract(q)));
            "paid_contracts" false () => w.paid_contracts();
            "close_preview" false (id: String) => w.close_preview(id);
            // `at_least`: the claim `close_preview` showed, unless signed before.
            "close_contract" false (id: String, confirm_unused: Option<bool>, at_least: Option<u64>) =>
                self.settled(chain().and_then(|c| {
                    w.close_contract(c, id, confirm_unused == Some(true), at_least)
                }));
            "force_close_fees" false (id: String, explorer: Option<String>) =>
                chain().and_then(|c| w.force_close_fees(c, id, explorer));
            "force_close_contract" false (id: String, trial: DisputeTrial) =>
                self.settled(chain().and_then(|c| w.force_close_contract(c, id, trial)));
            "contract_safety" false (
                id: String,
                exit_margin: Option<u32>,
                timeout_slack: Option<u32>
            ) => exit_margin.map_or_else(|| self.exit_margin(w), Ok)
                .and_then(|margin| w.contract_safety(id, margin, timeout_slack.unwrap_or(6)));
            "contract_inspection" false (id: String) => w.contract_inspection(id);
            "allow_publication_fee" true (id: String, sats: u64) =>
                w.allow_publication_fee(id, sats);
            "exit_consent" false () => w.exit_consent();
            "consent_to_exit" true (address: String, exit_margin: Option<u32>) =>
                w.consent_to_exit(address, exit_margin.unwrap_or(DEFAULT_EXIT_MARGIN));
            "revoke_exit_consent" true () => w.revoke_exit_consent();
            "drive_exits" false () => self.settled(
                self.exit_margin(w).and_then(|margin| chain().and_then(|c| w.drive_exits(c, margin)))
            );
            "recoveries" false () => w.recoveries();
            "give_up_recovery" true (id: String) => w.give_up_recovery(id);

            // Cold storage.
            "cold" false () => w.cold();
            "set_cold" true (
                key: String,
                script: Option<String>,
                threshold: u64,
                keep: u64,
                max_fee_percent: f64,
                birthday: Option<u32>,
                privacy: Option<bool>
            ) => w.set_cold(
                key,
                script,
                threshold,
                keep,
                max_fee_percent,
                birthday,
                privacy.unwrap_or(false)
            );
            "clear_cold" true () => w.clear_cold();
            "run_cold" true () => chain().and_then(|c| w.run_cold(c));
            "pairing_code" false () => w.pairing_code();

            // Bridges (connected apps over Nostr Wallet Connect).
            "bridges" false () => w.bridges();
            "add_bridge" true (url: String, pairing: Option<String>, allow_http: bool) =>
                w.add_bridge(url, pairing, allow_http);
            "adopt_bridge" true (relays: Vec<String>) =>
                w.adopt_bridge(with_default_relays(w, relays));
            "remove_bridge" true (url: String) => w.remove_bridge(url);
            "set_bridge_rules" true (url: String, rules: Option<TopUpRules>) =>
                w.set_bridge_rules(url, rules);
            "bridge_account" false (url: String) => w.bridge_account(url);
            "connect_app" true (url: String, terms: AppTerms) => w.connect_app(url, terms);
            "revoke_app" true (url: String, key: String) => w.revoke_app(url, key);
            "bridge_address" true (url: String, name: Option<String>) =>
                w.bridge_address(url, name);
            "bridge_zap_key" true (url: String, key: Option<String>) =>
                w.bridge_zap_key(url, key);
            "top_up_bridge" true (url: String, amount_msat: u64, max_fee_msat: Option<u64>) =>
                w.top_up_bridge(url, amount_msat, max_fee_msat);
            "withdraw_bridge" true (url: String, amount_msat: u64) =>
                w.withdraw_bridge(url, amount_msat);
            "top_up_bridges" true () => w.top_up_bridges();
            "dust" false () => w.dust();
            "donate_dust" true (place: DustPlace, url: String, amount_msat: u64) =>
                w.donate_dust(place, url, amount_msat);
            // The notes of the bridge as text to import elsewhere.
            "export_bridge" true (url: String) => w.export_bridge(url);
            "import_notes" true (export: String) => w.import_notes(export);
            "imported_notes" false () => w.imported_notes();
            "discard_imported" true (source: String) => w.discard_imported(source);

            // Backups. Files go in and out as base64 in the answers and
            // arguments, never as paths of the view's choosing: the host
            // stages them in directories of the wallet's own.
            "backup_stamp" false () => Ok::<_, LicashError>(w.backup_stamp());
            "backup_unread" false (present: Value) =>
                read(present).and_then(|p| w.backup_unread(p));
            "backup_published" true (generation: u64) => w.backup_published(generation);
            "prepare_backup" false (present: Value, force: bool, others: Vec<Staged>) =>
                self.prepare_backup(w, present, force, others);
            "export_state_bundle" false () => self.export_state_bundle(w);

            // Backups at the hubs: written by the rounds unless turned off.
            "hub_backups" false () => w.hub_backups();
            "set_hub_backups" true (on: bool) => w.set_hub_backups(on);
            "hub_backup_status" false () => w.hub_backup_status()
                .map(|hubs| hubs.iter().map(hub_backups::status).collect::<Vec<_>>());
            "restore_from_hubs" true (urls: Vec<String>) =>
                w.restore_from_hubs(urls).map(hub_backups::restored);
        }
    }
}

/// How often the wallet's file is looked in for an opening just started.
const OPENING_LOOK: Duration = Duration::from_millis(250);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A vault being opened, as the wallet's file lists it.
    fn record(id: &str) -> Contract {
        serde_json::from_value(json!({
            "id": id, "hub": "http://hub", "state": {"type": "opening"}, "mock": false,
            "cap": 1000, "covers_msat": 0, "price": 0, "funded": 0,
            "funded_received": false, "paid_from": 0, "protects_until": 0,
            "closes_at": 0, "funding": null, "created_at": 0, "step": null,
            "transfer": null,
        }))
        .unwrap()
    }

    fn host(dir: &Path) -> Arc<Host> {
        Host::new(dir, |_| {}).unwrap()
    }

    /// The seed and the whole state are asked about, and nothing else is,
    /// so that the dialog is not worn out by ordinary calls.
    #[test]
    fn only_the_secret_reads_are_confirmed() {
        for method in ["words", "export_state_bundle"] {
            let asked = confirmation(method).unwrap();
            assert!(asked.title.ends_with('?'));
            assert!(asked.body.contains("take your money"));
        }
        for method in ["state", "balance", "export_backup", "restore", "unknown"] {
            assert_eq!(confirmation(method), None, "{method}");
        }
        let declined = declined();
        assert_eq!(declined["kind"], "invalid");
        assert_eq!(declined["message"], "declined in the confirmation");
    }

    /// The opening is answered once it is in the file, while it goes on
    /// holding the vaults' driving: another is refused meanwhile, and the
    /// rounds start none. Its end frees them.
    #[test]
    fn an_opening_is_answered_once_stored_and_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let file: Arc<Mutex<Vec<Contract>>> = Arc::default();
        let (release, released) = mpsc::channel::<()>();
        let ended = Arc::new(AtomicBool::new(false));
        let (stored, finished) = (file.clone(), ended.clone());
        let started = Instant::now();
        let answered = host
            .open_early(
                || Ok(lock(&file).clone()),
                move || {
                    std::thread::sleep(Duration::from_millis(400));
                    lock(&stored).push(record("aa"));
                    // The garbling and the funding's depth: minutes.
                    released.recv().unwrap();
                    finished.store(true, Ordering::SeqCst);
                    Ok(record("aa"))
                },
            )
            .unwrap();
        assert_eq!(answered.id, "aa");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!ended.load(Ordering::SeqCst), "the opening goes on");
        assert!(lock(&host.background).contracting);
        let refused = host
            .open_early(|| Ok(lock(&file).clone()), || Ok(record("bb")))
            .unwrap_err();
        assert!(matches!(refused, LicashError::Invalid { .. }), "{refused}");
        assert_eq!(lock(&file).len(), 1, "the other opened nothing");

        release.send(()).unwrap();
        for _ in 0..100 {
            if !lock(&host.background).contracting {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(ended.load(Ordering::SeqCst));
        assert!(!lock(&host.background).contracting);
    }

    /// A failure before the opening is in the file is the call's.
    #[test]
    fn an_opening_failing_before_it_is_stored_fails_the_call() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let revision = host.state().revision;
        let failed = host
            .open_early(
                || Ok(Vec::new()),
                || {
                    Err(LicashError::Unavailable {
                        reason: "no chain".into(),
                    })
                },
            )
            .unwrap_err();
        assert!(
            matches!(failed, LicashError::Unavailable { .. }),
            "{failed}"
        );
        assert!(host.state().revision > revision, "the view asks again");
        for _ in 0..100 {
            if !lock(&host.background).contracting {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!lock(&host.background).contracting);
    }

    /// An opening that panics frees the driving too, and fails the call.
    #[test]
    fn an_opening_that_panics_frees_the_driving() {
        let dir = tempfile::tempdir().unwrap();
        let host = host(dir.path());
        let failed = host
            .open_early(|| Ok(Vec::new()), || panic!("the driver broke"))
            .unwrap_err();
        assert!(matches!(failed, LicashError::Failed { .. }), "{failed}");
        for _ in 0..100 {
            if !lock(&host.background).contracting {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!lock(&host.background).contracting);
    }
}
