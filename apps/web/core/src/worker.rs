//! Single-worker lifecycle and JSON dispatch.

use std::{cell::RefCell, collections::HashMap, path::Path, rc::Rc, sync::Arc};

use licash::{address::OwnerKeys, spend::ChainProfile};
use licash_blockdn::{self as blockdn, Named};
use licash_mobile::{bearers, MoveQuote};
use licash_wallet::{
    give_up_notes_in_place, upgrade_stamp, upgrade_summary, Msat, Phrase, Secret, UpgradeSummary,
    Wallet,
};
use rand_core::{OsRng, RngCore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sqlite_wasm_rs::{
    vfs::{memvfs::MemVfsUtil, transfer::DbTransfer as _, VfsFilesManager as _},
    WasmOsCallback,
};
use sqlite_wasm_vfs::sahpool::{self, OpfsSAHError, OpfsSAHPoolCfgBuilder, OpfsSAHPoolUtil};
use tokio::sync::Mutex;
use wasm_bindgen::prelude::*;
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

use crate::{
    backups, cold, devices, donations,
    esplora::{self, Esplora},
    fees,
    fetch::Fetch,
    filters::Filters,
    health::{Bitcoin, Health},
    hubbackups, identities,
    metadata::{self, Metadata, Stored},
    moves,
    nostr_ops::Nostr,
    offers, onchain,
    operations::{self as ops, WebWallet},
    payouts, sending,
    views::*,
    weblog,
};

const WALLET: &str = "/licash/wallet.sqlite";
/// The files the browser's pool of SQLite files holds room for (each takes
/// the space of its content only): the wallet's and the settings, and a
/// wallet of its own for each identity, each with a journal while written.
/// The pool grows to this when the page opens, if it is smaller: a wallet
/// made before identities had room for six.
const POOL_FILES: usize = 64;
const SETTINGS: &str = "/licash/web.sqlite";
/// The settings kept beside the wallet: whether its words are yet to be
/// shown (`"1"`, only a wallet made here has it).
const WORDS_DUE: &str = "words_due";
/// Whether the person is to be asked to write down the block the wallet began
/// looking from, which a wallet made here learns after its words were shown
/// ([`metadata::Note`]):
/// - absent: never asked. Every wallet made before this existed, every
///   restored wallet, and every wallet whose words were shown with the
///   birthday known are so: their birthday is read in the settings;
/// - `"later"`: the words were shown at creation without a birthday, and
///   it is asked once looking learns one. Written only by that showing: if
///   it cannot be written, nothing is asked later;
/// - `"1"`: due, until the person is told (`birthday_noted`) or the words
///   are shown again;
/// - cleared: the row is gone, as absent.
const BIRTHDAY_DUE: &str = "birthday_due";
/// The block server of filters, as Android's `cdn`: "" for none, else a URL;
/// none kept for the default.
const CDN: &str = "cdn";
const NO_WALLET: &str = "no wallet is open";

/// How long a round may go on looking in blocks: the rounds are twenty
/// seconds apart, and what the page is told comes between slices.
const SCAN_BUDGET: Duration = Duration::from_secs(10);

enum Storage {
    Memory,
    Opfs(OpfsSAHPoolUtil),
}

impl Storage {
    fn name(&self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Opfs(_) => "opfs",
        }
    }

    /// Delete the wallets of the identities of the wallet at `wallet`: those
    /// the pool holds (every one, if the wallet was locked), else, in memory,
    /// those numbered `known`.
    fn delete_codes(&self, wallet: &str, known: &[u32]) -> Result<(), Failure> {
        let dir = identities::files_of(wallet);
        match self {
            Self::Memory => known
                .iter()
                .try_for_each(|index| self.delete(&format!("{dir}{index}.sqlite"))),
            Self::Opfs(pool) => {
                // Names, journals included, as the pool lists them.
                let names = pool.names().map_err(Failure::failed)?;
                for name in names.into_iter().filter(|n| n.starts_with(&dir)) {
                    pool.remove(&name).map_err(Failure::failed)?;
                }
                Ok(())
            }
        }
    }

    fn delete(&self, path: &str) -> Result<(), Failure> {
        for file in [format!("{path}-journal"), path.to_owned()] {
            match self {
                Self::Memory => {
                    memory()?.remove(&file).map_err(Failure::failed)?;
                }
                Self::Opfs(pool) => {
                    pool.remove(&file).map_err(Failure::failed)?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Worker {
    // The frames of an animated bearer QR code read so far.
    bearer_scan: licash_mobile::BearerScan,
    storage: Option<Rc<Storage>>,
    wallet: Option<Rc<WebWallet>>,
    // The persistent wallet database deliberately holds no seed and no words.
    // Keep them unsealed for the explicit words reveal while unlocked.
    secret: Option<Secret>,
    deploy_hubs: Vec<String>,
    deploy_providers: Vec<String>,
    // Where Bitcoin is read: the deploy's, the person's (kept in the settings
    // file), else the network's default. Both as an Esplora's API base.
    deploy_chain: Option<String>,
    chain: Option<String>,
    // The block server (BIP158 filters) the deploy names, and the person's
    // own, as the settings file keeps it ("cdn": none kept is the default),
    // and the one read from while a source is named.
    deploy_cdn: Option<Named>,
    cdn: Option<Named>,
    filters: Option<Arc<Filters>>,
    /// What the chain source's mempool listed for the wallet, kept across
    /// slices.
    relayed: Arc<esplora::Relayed>,
    // The first block the wallet looked in for payments, kept in the
    // settings file once known.
    birthday: Option<u32>,
    // Whether the chain source was found to serve the wallet's network.
    chain_checked: bool,
    // The last look in blocks, the coins on their way, and the times of the
    // blocks of the coins found. A look that failed is said by the Bitcoin
    // connection (`health.chain`), not as a problem.
    scan: Option<Scan>,
    incoming: Vec<Activity>,
    times: HashMap<u32, i64>,
    // The blocks of deposits looked at, and when, as rounds go.
    refunds_looked: HashMap<String, u32>,
    // A look in blocks is under way: one at a time.
    scanning: bool,
    // What Nostr found or took, while a wallet is open.
    nostr: Rc<Nostr>,
    problem: Option<String>,
    // How the hubs and relays answered, as the connections say.
    health: Health,
    // A refresh was asked and its round has not finished.
    checking: bool,
    revision: u64,
    relearned: Option<Instant>,
    // When a round last asked the hubs whether the bearer notes waiting were taken.
    bearers_looked: Option<Instant>,
    // How many such looks in a row no hub answered.
    bearers_unanswered: u32,
    // When the backups at the hubs may next be written and read back.
    hub_backups_next: Option<Instant>,
    // The contacts, as the settings file keeps them, where there is none
    // (a wallet kept in memory): gone with the wallet.
    contacts_in_memory: Option<String>,
    // What donations remember while the wallet is open.
    donations: Rc<donations::Session>,
    // The chain's height as last read while following payouts: 0 before.
    tip: u32,
    // The wallet was made here and its words never shown since, as the
    // settings file says (`WORDS_DUE`): none asked of one that cannot say.
    words_due: bool,
    // Whether the person is to be told to write the birthday down, as the
    // settings file says (`BIRTHDAY_DUE`).
    birthday_note: metadata::Note,
    // The wallet did not open because it is of a build before value notes:
    // what its owner may keep of it, and the words it was unlocked with, to
    // open it once its notes are given up (`give_up_notes`).
    upgrade: Option<(UpgradeSummary, Secret)>,
}

impl Worker {
    fn provider_list(&self) -> Vec<String> {
        // The deploy's, then those announced on Nostr; the wallet's market
        // ranks them.
        merge_providers(&self.deploy_providers, &self.nostr.providers())
    }

    /// The block server the wallet reads filters from while it looks in
    /// blocks, if one is named or its network has one: none, and blocks are
    /// read whole.
    fn filters(&mut self) -> Option<Arc<Filters>> {
        let profile = self.wallet.as_ref()?.network();
        let url = blockdn::source(profile, self.cdn.as_ref(), self.deploy_cdn.as_ref())?;
        match &self.filters {
            Some(kept) if kept.base() == url => {}
            _ => self.filters = Some(Arc::new(Filters::new(url, profile))),
        }
        self.filters.clone()
    }

    /// The base of the Esplora the wallet reads Bitcoin from, if it has one.
    fn chain_base(&self) -> Option<String> {
        let wallet = self.wallet.as_ref()?;
        let named = self.chain.as_deref().or(self.deploy_chain.as_deref());
        let url = named.or_else(|| esplora::default_source(wallet.network()))?;
        esplora::base(url).ok()
    }

    fn state(&self) -> Value {
        let network = self
            .wallet
            .as_ref()
            .and_then(|wallet| Network::of(wallet.network()).ok());
        let (stored, problem) = if network.is_some() {
            (Stored::Open, self.problem.as_deref())
        } else if let Some(Storage::Opfs(pool)) = self.storage.as_deref() {
            match persisted(pool) {
                Ok((metadata, wallet)) => {
                    let (stored, problem) = metadata::classify(&metadata, wallet);
                    (stored, problem.or(self.problem.as_deref()))
                }
                Err(_) => (Stored::Partial, Some(metadata::SETTINGS_UNSUPPORTED)),
            }
        } else {
            (Stored::None, self.problem.as_deref())
        };
        let hubs: Vec<String> = self
            .wallet
            .as_ref()
            .and_then(|wallet| wallet.hubs().ok())
            .map(|hubs| hubs.into_iter().map(|(url, _)| url).collect())
            .unwrap_or_default();
        let chain = self.chain_base();
        // Nothing reads Bitcoin until the person asks (a Bitcoin code, a
        // restore naming a block, a reset): until then, no connection to it.
        let used = self.birthday.is_some()
            || self
                .wallet
                .as_ref()
                .is_some_and(|wallet| wallet.silent_next().ok().flatten().is_some());
        let bitcoin = chain.as_ref().filter(|_| used).map(|_| Bitcoin {
            scan: self.scan.as_ref().map(|s| (s.next, s.height)),
        });
        // What carries the vaults on last said, on Bitcoin's row.
        #[cfg(feature = "vaults")]
        let health = {
            let mut health = self.health.clone();
            health.vaults = crate::vault::vaults().trouble();
            health
        };
        #[cfg(not(feature = "vaults"))]
        let health = &self.health;
        let state = json!({
            "open": network.is_some(), "network": network,
            "chain": chain.map(|base| format!("esplora+{base}")), "tor": false,
            "scan": self.scan, "incoming": self.incoming, "problem": problem,
            "connections": health.connections(&hubs, bitcoin), "checking": self.checking,
            "revision": self.revision, "stored": stored,
            "upgrade": self.upgrade.as_ref().map(|(summary, _)| summary),
            "hub_backups_due": self
                .wallet
                .as_ref()
                .is_some_and(|wallet| hubbackups::due(wallet.as_ref())),
        });
        // Each vault's exit as the last round left it, as the desktop host's.
        #[cfg(feature = "vaults")]
        let state = crate::vault::with_exits(state);
        state
    }

    fn opened(&mut self, wallet: WebWallet, secret: Secret) {
        self.wallet = Some(Rc::new(wallet));
        self.secret = Some(secret);
        self.forget_looks();
        // The times learned in earlier sessions: lines on Bitcoin are dated
        // before the first look in blocks.
        if let Some(wallet) = &self.wallet {
            self.times = licash_mobile::block_times::read(wallet.path());
        }
        self.words_due = false;
        self.birthday_note = metadata::Note::Absent;
        if matches!(self.storage.as_deref(), Some(Storage::Opfs(_))) {
            let chain = metadata::setting(SETTINGS, "chain").ok().flatten();
            self.chain = chain.and_then(|c| esplora::base(&c).ok());
            let birthday = metadata::setting(SETTINGS, "birthday").ok().flatten();
            self.birthday = birthday.and_then(|b| b.parse().ok());
            // None kept, or a value that cannot be read, is the default.
            let cdn = metadata::setting(SETTINGS, CDN).ok().flatten();
            self.cdn = cdn.and_then(|c| Named::parse(&c).ok());
            // Only a marker says so: a wallet of before it, or a setting
            // that cannot be read, asks nothing of the person.
            let due = metadata::setting(SETTINGS, WORDS_DUE).ok().flatten();
            self.words_due = due.as_deref() == Some("1");
            let note = metadata::setting(SETTINGS, BIRTHDAY_DUE).ok().flatten();
            self.birthday_note = metadata::Note::of(note.as_deref());
        }
        // A page reloaded resumes an opening from its last step.
        #[cfg(feature = "vaults")]
        if let Some(wallet) = self.wallet.clone() {
            let providers = self.provider_list();
            crate::vault::carry_on(wallet, self.chain_base(), providers);
        }
    }

    fn close(&mut self) {
        self.contacts_in_memory = None;
        self.donations = Rc::default();
        self.wallet = None;
        self.secret = None;
        self.chain = None;
        self.birthday = None;
        self.cdn = None;
        self.filters = None;
        self.words_due = false;
        self.birthday_note = metadata::Note::Absent;
        self.upgrade = None;
        self.forget_looks();
    }

    /// How fast the hub at `url` answered when the rounds last asked, in ms:
    /// none if it did not, or was not asked yet.
    fn hub_answers_ms(&self, url: &str) -> Option<u64> {
        let url = url.trim().trim_end_matches('/').to_owned();
        self.health.connections(&[url], None).first()?.ms
    }

    /// The chain's height as far as known, for what the wallet's vaults
    /// agreed: the last look in blocks, or following payouts.
    fn known_tip(&self) -> Option<u32> {
        let scanned = self.scan.as_ref().map_or(0, |s| s.height);
        Some(scanned.max(self.tip)).filter(|tip| *tip > 0)
    }

    /// Forget what the rounds of the wallet that was open found.
    fn forget_looks(&mut self) {
        self.problem = None;
        self.relearned = None;
        self.bearers_looked = None;
        self.bearers_unanswered = 0;
        self.hub_backups_next = None;
        self.health.forget();
        self.checking = false;
        self.chain_checked = false;
        self.scan = None;
        self.incoming.clear();
        self.times.clear();
        self.tip = 0;
        self.refunds_looked.clear();
        self.nostr.reset();
    }
}

thread_local! {
    static WORKER: RefCell<Worker> = RefCell::default();
}
static BUSY: Mutex<()> = Mutex::const_new(());
const OPFS_ATTEMPTS: u32 = 40;
const OPFS_RETRY: Duration = Duration::from_millis(500);

/// Whether the browser refused a file of the wallet because another handle holds it.
fn held_elsewhere(error: &JsValue) -> bool {
    js_sys::Reflect::get(error, &"name".into())
        .ok()
        .and_then(|name| name.as_string())
        .is_some_and(|name| name == "NoModificationAllowedError")
}

fn persisted(pool: &OpfsSAHPoolUtil) -> Result<(Metadata, bool), Failure> {
    let settings = pool.contains(SETTINGS).map_err(Failure::failed)?;
    let wallet = pool.contains(WALLET).map_err(Failure::failed)?;
    Ok((metadata::inspect(SETTINGS, settings), wallet))
}

fn serialize(value: impl Serialize) -> Result<Value, Failure> {
    serde_json::to_value(value).map_err(Failure::failed)
}

fn args_of<T: DeserializeOwned>(args: Value) -> Result<T, Failure> {
    let args = if args.is_null() { json!({}) } else { args };
    serde_json::from_value(args).map_err(|error| Failure::invalid(format!("arguments: {error}")))
}

fn to_js(value: &Value) -> JsValue {
    // Rust generated this JSON, so parsing it in JS cannot fail.
    js_sys::JSON::parse(&value.to_string()).expect("serialized JSON")
}

fn from_js(args: &JsValue) -> Result<Value, Failure> {
    if args.is_null() || args.is_undefined() {
        return Ok(Value::Null);
    }
    let raw =
        js_sys::JSON::stringify(args).map_err(|_| Failure::invalid("arguments must be JSON"))?;
    let raw = Zeroizing::new(String::from(raw));
    serde_json::from_str(&raw).map_err(Failure::invalid)
}

fn storage_mode() -> Result<Rc<Storage>, Failure> {
    WORKER
        .with_borrow(|worker| worker.storage.clone())
        .ok_or_else(|| Failure::invalid("initialize wallet storage first"))
}

fn current_wallet() -> Result<Rc<WebWallet>, Failure> {
    WORKER
        .with_borrow(|worker| worker.wallet.clone())
        .ok_or_else(|| Failure::invalid(NO_WALLET))
}

fn changed() {
    WORKER.with_borrow_mut(|worker| worker.revision = worker.revision.saturating_add(1));
}

#[wasm_bindgen(typescript_custom_section)]
const STORAGE_TYPE: &str = r#"export function storage(): Promise<"opfs" | "memory">;"#;

#[wasm_bindgen(skip_typescript)]
pub async fn storage() -> String {
    let _busy = BUSY.lock().await;
    if let Ok(storage) = storage_mode() {
        return storage.name().into();
    }
    console_error_panic_hook::set_once();
    weblog::install();
    #[cfg(feature = "vaults")]
    crate::vault::install();
    // Initialize SQLite's built-in memory VFS before making OPFS default.
    unsafe { sqlite_wasm_rs::sqlite3_initialize() };
    let cfg = OpfsSAHPoolCfgBuilder::new()
        .directory("licash")
        .clear_on_init(false)
        .initial_capacity(POOL_FILES)
        .build();
    let mut attempt = 1;
    let storage = loop {
        match sahpool::install::<WasmOsCallback>(&cfg, true).await {
            Ok(pool) => break Storage::Opfs(pool),
            // A reload leaves the old page's worker holding the files for a
            // moment: a wallet in the middle of a long call must not be taken
            // for no wallet, and the page for a first run.
            Err(OpfsSAHError::Opfs { value, .. })
                if attempt < OPFS_ATTEMPTS && held_elsewhere(&value) =>
            {
                attempt += 1;
                crate::relay::sleep(OPFS_RETRY).await;
            }
            Err(_) => break Storage::Memory,
        }
    };
    let name = storage.name().into();
    WORKER.with_borrow_mut(|worker| worker.storage = Some(Rc::new(storage)));
    name
}

#[wasm_bindgen]
pub fn state() -> JsValue {
    WORKER.with_borrow(|worker| to_js(&worker.state()))
}

#[wasm_bindgen]
pub async fn call(
    method: String,
    args: JsValue,
    progress: Option<js_sys::Function>,
) -> Result<JsValue, JsValue> {
    let run = answering(method, args);
    match progress {
        None => run.await,
        Some(tell) => {
            licash_wallet::progress::watching(
                std::rc::Rc::new(move |label| {
                    let _ = tell.call1(&JsValue::NULL, &JsValue::from_str(label));
                }),
                run,
            )
            .await
        }
    }
}

async fn answering(method: String, args: JsValue) -> Result<JsValue, JsValue> {
    // A vault's fold and force close take about 40 s: held off other calls,
    // the wallet would be of no use meanwhile. The vaults serialize their own.
    let _busy = if keeps_wallet_free(&method) {
        None
    } else {
        Some(match BUSY.try_lock() {
            Ok(held) => held,
            Err(_) => {
                licash_wallet::progress::stage("Waiting for the wallet");
                BUSY.lock().await
            }
        })
    };
    let result = match from_js(&args) {
        Ok(args) => dispatch(&method, args).await,
        Err(error) => Err(error),
    };
    result
        .map(|value| to_js(&value))
        .map_err(|error| to_js(&error.json()))
}

/// Whether the call `method` runs without holding the worker's lock: those
/// of a vault that may wait for what drives the vaults, or take a long while
/// (its opening, close and force close).
fn keeps_wallet_free(method: &str) -> bool {
    #[cfg(feature = "vaults")]
    return crate::vault::dispatch::runs_free(method);
    #[cfg(not(feature = "vaults"))]
    {
        let _ = method;
        false
    }
}

/// One round: what is under way finished, the hubs and the mailbox looked
/// in, then the blocks, a slice at a time for up to [`SCAN_BUDGET`] with
/// the wallet free between slices. `progress`, if given, is called after
/// each slice, for the page to be told how far the look in blocks is.
#[wasm_bindgen]
pub async fn round(progress: Option<js_sys::Function>) {
    round_of_the_wallet().await;
    catch_up(progress.as_ref()).await;
    hub_backups().await;
}

/// The least time between two rounds of the backups at the hubs.
const HUB_BACKUPS: Duration = Duration::from_secs(30 * 60);

/// The backups at the hubs written where due and read back where an audit is
/// due, at most every [`HUB_BACKUPS`], once the look in blocks has caught up
/// (or there is none). Each hub has a time of day of its own, so most rounds
/// do nothing; a failure is logged, and tried again by a later round.
async fn hub_backups() {
    let due = WORKER.with_borrow_mut(|worker| {
        let caught_up = worker
            .scan
            .as_ref()
            .is_none_or(|scan| scan.next > scan.height);
        let due = caught_up
            && worker
                .hub_backups_next
                .is_none_or(|next| Instant::now() >= next);
        if due {
            worker.hub_backups_next = Some(Instant::now() + HUB_BACKUPS);
        }
        due
    });
    if !due {
        return;
    }
    let _busy = BUSY.lock().await;
    let Ok(wallet) = current_wallet() else { return };
    if hubbackups::enabled(wallet.as_ref()).unwrap_or(false) {
        #[cfg(feature = "vaults")]
        let tip = crate::vault::vaults().tip(wallet.as_ref());
        #[cfg(not(feature = "vaults"))]
        let tip = 0;
        if let Err(e) = hubbackups::publish_contracts(wallet.as_ref(), tip) {
            tracing::warn!("the contracts' backup records not updated: {e}");
        }
    }
    match hubbackups::round(wallet.as_ref(), now()).await {
        Ok(done) => {
            for why in &done.reasons {
                tracing::warn!("a hub backup did not go through: {why}");
            }
            if done.written > 0 {
                WORKER.with_borrow_mut(|worker| {
                    worker.revision = worker.revision.saturating_add(1);
                });
            }
        }
        Err(e) => tracing::warn!("hub backups: {e}"),
    }
}

async fn round_of_the_wallet() {
    let _busy = BUSY.lock().await;
    let Ok(wallet) = current_wallet() else { return };
    let relearn = WORKER.with_borrow_mut(|worker| {
        let due = worker
            .relearned
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(600));
        if due {
            worker.relearned = Some(Instant::now());
        }
        due
    });
    let nostr = WORKER.with_borrow(|worker| worker.nostr.clone());
    let round = ops::round(&wallet, &nostr, relearn).await;
    WORKER.with_borrow_mut(|worker| {
        let health = worker.health.clone();
        worker.health.apply(round.looked);
        if round.changed
            || worker.problem != round.problem
            || worker.health != health
            || worker.checking
        {
            worker.revision = worker.revision.saturating_add(1);
        }
        worker.problem = round.problem;
        worker.checking = false;
    });
    follow_payouts(&wallet).await;
    run_cold(&wallet).await;
    top_up_bridges(&wallet).await;
    look_into_bearers(&wallet).await;
    #[cfg(feature = "vaults")]
    {
        let base = WORKER.with_borrow(Worker::chain_base);
        let providers = WORKER.with_borrow(Worker::provider_list);
        crate::vault::carry_on(wallet.clone(), base, providers);
    }
    write_balance_down(&wallet);
}

/// Take the payouts under way on, once a round: the chain source's, as the
/// claims are made and broadcast through it. The page is told as they go.
async fn follow_payouts(wallet: &WebWallet) {
    if !payouts::under_way(wallet).unwrap_or(false) {
        WORKER.with_borrow_mut(|worker| worker.health.follow = None);
        return;
    }
    let Ok(chain) = chain_source() else { return };
    let followed = payouts::follow(wallet, &chain).await;
    WORKER.with_borrow_mut(|worker| {
        // A failure is tried again next round: said on Bitcoin's row, not
        // as a problem.
        match followed {
            Ok((tip, _)) => {
                worker.tip = tip.unwrap_or(worker.tip);
                worker.health.follow = None;
            }
            Err(error) => worker.health.follow = Some(error.to_string()),
        }
        worker.revision = worker.revision.saturating_add(1);
    });
}

/// Cold storage, once a round if there is one: its coins looked for and a
/// withdrawal made if due, through the chain source's. Nothing is asked of
/// the network for a wallet with none.
async fn run_cold(wallet: &WebWallet) {
    if !wallet.cold().is_ok_and(|cold| cold.is_some()) {
        return;
    }
    let Ok(chain) = chain_source() else { return };
    let providers = WORKER.with_borrow(Worker::provider_list);
    if cold::run(wallet, &chain, &providers).await.is_ok() {
        WORKER.with_borrow_mut(|worker| worker.revision = worker.revision.saturating_add(1));
    }
}

/// The bridges whose rules say so topped up, once a round: nothing is asked
/// of the network for a wallet whose bridges have none.
async fn top_up_bridges(wallet: &WebWallet) {
    if licash_mobile::bridges::top_up_all(wallet)
        .await
        .is_ok_and(|done| !done.is_empty())
    {
        WORKER.with_borrow_mut(|worker| worker.revision = worker.revision.saturating_add(1));
    }
}

/// If a bearer note waits and no round asked the hubs about one for
/// [`bearers::look_wait`], ask whether it was taken, as Android's rounds do:
/// sooner again after a look no hub answered. Never takes one back; the page
/// is told when a note's state changed.
async fn look_into_bearers(wallet: &WebWallet) {
    let due = WORKER.with_borrow(|worker| {
        let wait = bearers::look_wait(worker.bearers_unanswered);
        worker
            .bearers_looked
            .is_none_or(|last| last.elapsed() >= wait)
    });
    if !due {
        return;
    }
    let waiting = bearers::list(wallet).is_ok_and(|all| {
        all.iter()
            .any(|b| b.state == licash_mobile::BearerStatus::Waiting)
    });
    if !waiting {
        return;
    }
    WORKER.with_borrow_mut(|worker| worker.bearers_looked = Some(Instant::now()));
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX));
    let looked = bearers::check(wallet).await;
    let unheard = looked
        .as_ref()
        .map_or(true, |items| bearers::unheard(items, since));
    WORKER.with_borrow_mut(|worker| {
        worker.bearers_unanswered = if unheard {
            worker.bearers_unanswered.saturating_add(1)
        } else {
            0
        };
        if looked.is_ok() {
            worker.revision = worker.revision.saturating_add(1);
        }
    });
}

/// Write the balance down for Stats, as Android does after each look at the
/// wallet: it asks nothing of the file unless the balance changed or a day
/// passed. A failure costs only that history.
fn write_balance_down(wallet: &WebWallet) {
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX));
    if let Ok(balance) = ops::balance(wallet) {
        let _ = crate::stats::record(wallet, &balance, at);
    }
}

const THERE_ALREADY: &str = "a wallet is there already; nothing was overwritten";
const WRONG_WORDS: &str = "these words are not this wallet's: erase it first";

fn check_closed() -> Result<(), Failure> {
    if current_wallet().is_ok() {
        return Err(Failure::invalid("a wallet is already open"));
    }
    Ok(())
}

/// That the wallet file is of `seed`'s owner and of a network this build
/// serves, read as it is.
fn check_owner(seed: &[u8; 32]) -> Result<(), Failure> {
    let conn =
        rusqlite::Connection::open_with_flags(WALLET, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let (network, address): (String, Vec<u8>) = conn.query_row(
        "SELECT network, address FROM meta WHERE one = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let profile = network.parse::<ChainProfile>().map_err(Failure::invalid)?;
    Network::of(profile)?;
    let owner = OwnerKeys::from_seed(seed).map_err(Failure::failed)?;
    if owner.address().to_bytes().as_slice() != address {
        return Err(Failure::invalid(WRONG_WORDS));
    }
    Ok(())
}

fn open_seed_wallet(seed: &[u8; 32]) -> Result<WebWallet, Failure> {
    // Refuse mainnet and the wrong owner before the SDK opens read/write.
    check_owner(seed)?;
    let wallet = Wallet::open_with_seed(Path::new(WALLET), seed, Fetch)?;
    Network::of(wallet.network())?;
    Ok(wallet)
}

fn make_wallet(
    network: Network,
    password: Option<String>,
    words: Option<String>,
) -> Result<(), Failure> {
    let password = password.map(Zeroizing::new);
    let words = words.map(Zeroizing::new);
    check_closed()?;
    let storage = storage_mode()?;
    let phrase = match words.as_deref() {
        Some(words) => Phrase::parse(words)?,
        None => Phrase::generate(),
    };
    let seed = phrase.seed();
    let secret = Secret::from(phrase.clone());
    let wallet = match storage.as_ref() {
        Storage::Memory => Wallet::create_of(Path::new(WALLET), &phrase, network.profile(), Fetch)?,
        Storage::Opfs(pool) => {
            let (metadata, exists) = persisted(pool)?;
            let create_metadata = matches!(metadata, Metadata::Absent);
            if matches!(metadata, Metadata::Unsupported) {
                return Err(Failure::invalid(metadata::SETTINGS_UNSUPPORTED));
            }
            let existing = match (exists, words.is_some(), create_metadata) {
                (true, true, _) => Some(open_seed_wallet(&seed).map_err(|error| match error {
                    Failure::Invalid { .. } => error,
                    _ => Failure::invalid(WRONG_WORDS),
                })?),
                (false, _, true) => None,
                _ => {
                    return Err(Failure::invalid(
                        "wallet files already exist: unlock or erase first",
                    ))
                }
            };
            if existing
                .as_ref()
                .is_some_and(|wallet| wallet.network() != network.profile())
            {
                return Err(Failure::invalid(
                    "choose the network of the existing wallet",
                ));
            }
            let password = password.as_deref().map(String::as_str).unwrap_or_default();
            let created_at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .try_into()
                .map_err(Failure::failed)?;
            let blob = metadata::Sealed::seal(&secret, network, password, created_at)?;
            metadata::save(SETTINGS, &blob, create_metadata)?;
            match existing {
                Some(wallet) => wallet,
                None => {
                    let wallet = Wallet::create_without_seed(
                        Path::new(WALLET),
                        &seed,
                        network.profile(),
                        Fetch,
                    )?;
                    if words.is_none() {
                        if let Err(e) = hubbackups::set_enabled(&wallet, true) {
                            tracing::warn!("the choice of hub backups not recorded: {e}");
                        }
                    }
                    wallet
                }
            }
        }
    };
    let wallet = if words.is_none() {
        wallet.with_new_seed()
    } else {
        wallet
    };
    WORKER.with_borrow_mut(|worker| worker.opened(wallet, secret));
    if words.is_none() {
        words_to_save();
    }
    Ok(())
}

/// The wallet just made here has words the person has yet to see: kept, as
/// the desktop host keeps it, until they are shown ([`words_shown`]). Not
/// kept, it asks nothing of the person.
fn words_to_save() {
    let kept = keep(WORDS_DUE, Some("1")).is_ok();
    WORKER.with_borrow_mut(|worker| worker.words_due = kept);
}

/// The words were shown: no longer due. Kept due if that cannot be written:
/// asked again, not lost. The one that follows the wallet's creation, with
/// no birthday to show yet, leaves a note to ask for it once learned.
fn words_shown() {
    let (words_due, birthday_known) =
        WORKER.with_borrow(|worker| (worker.words_due, worker.birthday.is_some()));
    note_birthday(metadata::NoteEvent::Shown {
        words_due,
        birthday_known,
    });
    if words_due && keep(WORDS_DUE, None).is_ok() {
        WORKER.with_borrow_mut(|worker| worker.words_due = false);
    }
}

/// The wallet began looking and learned its birthday itself; `named` says the
/// person gave the block, or it was known. Due, if the words were shown
/// without it at creation. A restored wallet has no such note.
fn birthday_learned(named: bool) {
    note_birthday(metadata::NoteEvent::Learned { named });
}

/// The person was told to write the birthday down: no longer due. Kept due
/// if that cannot be written: asked again, not lost.
fn birthday_noted() {
    note_birthday(metadata::NoteEvent::Told);
}

/// Take `event` into the birthday note, kept before it is believed: a note
/// that cannot be kept stays as it was, which costs only the prompt.
fn note_birthday(event: metadata::NoteEvent) {
    let was = WORKER.with_borrow(|worker| worker.birthday_note);
    let now = metadata::note_after(was, event);
    if now != was && keep(BIRTHDAY_DUE, now.setting()).is_ok() {
        WORKER.with_borrow_mut(|worker| worker.birthday_note = now);
    }
}

/// The hub at `url` trusted, and what it says of itself now.
async fn trust_hub(url: &str, adding: bool) -> Result<Hub, Failure> {
    let wallet = current_wallet()?;
    let url = hub_url(url)?;
    let providers = WORKER.with_borrow(Worker::provider_list);
    crate::nostr_ops::keysets_witnessed(&wallet, &url, providers).await?;
    let info = if adding {
        wallet.add_hub(&url).await?
    } else {
        wallet.relearn_hub(&url).await?
    };
    Ok(Hub::of(url, &info, wallet.network()))
}

/// The log of the worker as one file to save, headed by what helps reading
/// it, as the desktop host's.
fn export_logs() -> backups::Staged {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let state = WORKER.with_borrow(Worker::state);
    let say = |value: &Value| value.as_str().unwrap_or("none").to_owned();
    let mut text = format!(
        "{}\n{}: {}, looked in to {}\n",
        weblog::build_line(env!("CARGO_PKG_VERSION"), option_env!("LICASH_REVISION")),
        say(&state["network"]),
        state["chain"].as_str().unwrap_or("no chain source"),
        state["scan"]["next"]
            .as_u64()
            .map_or("none".into(), |n| n.to_string()),
    );
    if let Some(problem) = state["problem"].as_str() {
        text += &format!("problem: {}\n", weblog::redact(problem));
    }
    text += &format!("\n== log\n{}\n", weblog::LOG.recent().join("\n"));
    backups::Staged {
        name: "licash-logs.txt".into(),
        base64: STANDARD.encode(text),
    }
}

fn unlock(password: String) -> Result<(), Failure> {
    let password = Zeroizing::new(password);
    check_closed()?;
    let storage = storage_mode()?;
    let Storage::Opfs(pool) = storage.as_ref() else {
        return Err(Failure::invalid(NO_WALLET));
    };
    let (metadata, exists) = persisted(pool)?;
    let Metadata::Sealed(blob) = metadata else {
        let (_, problem) = metadata::classify(&metadata, exists);
        return Err(Failure::invalid(problem.unwrap_or(NO_WALLET)));
    };
    let profile = blob
        .network
        .parse::<ChainProfile>()
        .map_err(Failure::invalid)?;
    Network::of(profile)?;
    let secret = blob.unseal(&password)?;
    let seed = secret.seed();
    let wallet = if exists {
        check_owner(&seed)?;
        offer_upgrade(&secret)?;
        let wallet = open_seed_wallet(&seed)?;
        if wallet.network() != profile {
            return Err(Failure::invalid(
                "wallet network does not match the sealed seed",
            ));
        }
        wallet
    } else {
        Wallet::create_without_seed(Path::new(WALLET), &seed, profile, Fetch)?
    };
    WORKER.with_borrow_mut(|worker| worker.opened(wallet, secret));
    Ok(())
}

const UPGRADE_DUE: &str = "this wallet is from before value notes: its coins can be kept and its notes given up to open it";

/// If the wallet file is of a build before value notes, keep what it holds
/// and the secret it is opened with for the person to decide
/// (`give_up_notes`), and refuse to open it.
fn offer_upgrade(secret: &Secret) -> Result<(), Failure> {
    let Some(summary) = upgrade_summary(Path::new(WALLET)).ok().flatten() else {
        return Ok(());
    };
    WORKER.with_borrow_mut(|worker| worker.upgrade = Some((summary, secret.clone())));
    changed();
    Err(Failure::invalid(UPGRADE_DUE))
}

/// The notes of the wallet that did not open for being of a build before
/// value notes given up, as its owner asked: the wallet as it was kept in the
/// browser's files beside it (with the wallets of its extra codes), its coins
/// kept, and the wallet opened. Nothing is changed unless there is room for
/// the copy. Answers where the copy is kept and the old wallet's file, for
/// the page to offer as a download.
async fn give_up_notes() -> Result<Value, Failure> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    check_closed()?;
    let (secret, summary) = WORKER
        .with_borrow(|worker| {
            worker
                .upgrade
                .as_ref()
                .map(|(s, secret)| (secret.clone(), s.clone()))
        })
        .ok_or_else(|| Failure::invalid("the wallet is of this build already"))?;
    let storage = storage_mode()?;
    let Storage::Opfs(pool) = storage.as_ref() else {
        return Err(Failure::invalid(NO_WALLET));
    };
    if upgrade_summary(Path::new(WALLET))?.as_ref() != Some(&summary) {
        return Err(Failure::invalid("the wallet changed: unlock it again"));
    }
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let stamp = upgrade_stamp(at.try_into().unwrap_or(i64::MAX));
    let aside = format!("{WALLET}.before-value-notes/{stamp}");
    let dir = identities::files_of(WALLET);
    let names = pool.names().map_err(Failure::failed)?;
    if names
        .iter()
        .any(|name| name.starts_with(&format!("{aside}/")))
    {
        return Err(Failure::invalid(format!("{aside} exists")));
    }
    let codes: Vec<String> = names
        .iter()
        .filter(|name| name.starts_with(&dir) && !name.ends_with("-journal"))
        .cloned()
        .collect();
    // The copies, and a journal for the wallet's rewriting.
    pool.ensure_capacity(names.len() + codes.len() + 2)
        .await
        .map_err(Failure::failed)?;
    let old = pool.export_db(WALLET).map_err(Failure::failed)?;
    let mut copies = vec![(format!("{aside}/wallet.sqlite"), old.as_slice())];
    let kept: Vec<Vec<u8>> = codes
        .iter()
        .map(|name| pool.export_db(name).map_err(Failure::failed))
        .collect::<Result<_, _>>()?;
    for (name, bytes) in codes.iter().zip(&kept) {
        let file = name.strip_prefix(&dir).unwrap_or(name);
        copies.push((
            format!("{aside}/wallet.sqlite.codes/{file}"),
            bytes.as_slice(),
        ));
    }
    let mut made = Vec::new();
    let copied = copies.iter().try_for_each(|(name, bytes)| {
        pool.import_db_unchecked(name, bytes)
            .map_err(Failure::failed)?;
        made.push(name.clone());
        Ok::<(), Failure>(())
    });
    let given = copied.and_then(|()| Ok(give_up_notes_in_place(Path::new(WALLET))?));
    if let Err(error) = given {
        for name in &made {
            let _ = pool.remove(name);
        }
        return Err(error);
    }
    WORKER.with_borrow_mut(|worker| worker.upgrade = None);
    changed();
    // Their wallets belong to the codes the old wallet kept: the new one has
    // none, and a code made later takes the same file names.
    for name in names.iter().filter(|name| name.starts_with(&dir)) {
        if let Err(error) = pool.remove(name) {
            tracing::warn!("a wallet of an old code is not removed: {error}");
        }
    }
    let wallet = open_seed_wallet(&secret.seed())?;
    WORKER.with_borrow_mut(|worker| worker.opened(wallet, secret));
    Ok(json!({
        "aside": aside,
        "copy": backups::Staged {
            name: format!("licash-wallet-before-value-notes-{stamp}.sqlite"),
            base64: STANDARD.encode(&old),
        },
    }))
}

fn configure(
    hubs: Vec<String>,
    providers: Vec<String>,
    relays: Vec<String>,
    chain: Option<String>,
    cdn: Option<String>,
) -> Result<(), Failure> {
    let chain = chain
        .filter(|c| !c.trim().is_empty())
        .map(|c| esplora::base(&c).map_err(Failure::invalid))
        .transpose()?;
    // The deploy's: none ("") or a URL; one that cannot be read is no name.
    let cdn = cdn.and_then(|c| Named::parse(&c).ok());
    let hubs = hubs
        .iter()
        .map(|u| hub_url(u))
        .collect::<Result<Vec<_>, _>>()?;
    let providers = providers
        .iter()
        .map(|u| http_url(u))
        .collect::<Result<Vec<_>, _>>()?;
    WORKER.with_borrow_mut(|worker| {
        worker.deploy_hubs = merge_providers(&[], &hubs);
        worker.deploy_providers = merge_providers(&[], &providers);
        worker.deploy_chain = chain;
        worker.deploy_cdn = cdn;
        worker.nostr.set_relays(relays);
    });
    Ok(())
}

async fn settings(chain: Option<String>, cdn: Option<String>) -> Result<Value, Failure> {
    let wallet = current_wallet()?;
    if let Some(chain) = chain {
        // Empty: the deploy's or the network's again. Named: only once it
        // is found to serve the wallet's network.
        let named = match chain.trim() {
            "" => None,
            text => Some(esplora::base(text).map_err(Failure::invalid)?),
        };
        if let Some(base) = &named {
            Esplora::new(base.clone(), wallet.network(), Fetch)
                .serves()
                .await
                .map_err(Failure::unavailable)?;
        }
        keep("chain", named.as_deref())?;
        WORKER.with_borrow_mut(|worker| {
            // A source named was just found to serve the wallet's network; a
            // cleared one falls back to the deploy's or the network's, which
            // are asked once, when read.
            worker.chain_checked = named.is_some();
            worker.chain = named;
            worker.scan = None;
            worker.health.chain = None;
        });
        changed();
    }
    if let Some(cdn) = cdn {
        // "default", a URL, or empty for none, as Android's.
        let named = Named::parse(&cdn).map_err(Failure::invalid)?;
        keep(CDN, named.kept().as_deref())?;
        WORKER.with_borrow_mut(|worker| {
            worker.cdn = (named != Named::Default).then_some(named);
            worker.filters = None;
        });
        changed();
    }
    Ok(WORKER.with_borrow(|worker| {
        let chain = worker.chain_base().map(|base| format!("esplora+{base}"));
        let cdn = worker
            .cdn
            .as_ref()
            .map_or_else(|| "default".into(), Named::shown);
        json!({"chain": chain, "cdn": cdn})
    }))
}

/// The most bytes of a backup's file, sealed.
fn snapshot_most() -> u64 {
    licash_mobile::snapshot::SEALED_MOST as u64
}

/// A scratch SQLite in the worker's memory, apart from the wallet's file: a
/// backup is made and checked in it.
struct Mem;

const SCRATCH: &str = "/scratch.sqlite";

impl backups::Scratch for Mem {
    fn open(&self, bytes: &[u8]) -> Result<rusqlite::Connection, Failure> {
        let util = memory()?;
        // One database at a time: what was there before is gone.
        util.remove(SCRATCH).map_err(Failure::failed)?;
        util.import_db(SCRATCH, bytes).map_err(Failure::failed)?;
        Ok(rusqlite::Connection::open_with_flags_and_vfs(
            SCRATCH,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
            "memvfs",
        )?)
    }

    fn read(&self) -> Result<Vec<u8>, Failure> {
        memory()?.export_db(SCRATCH).map_err(Failure::failed)
    }

    fn discard(&self) {
        if let Ok(util) = memory() {
            let _ = util.remove(SCRATCH);
        }
    }
}

/// SQLite's memory VFS, which `sqlite3_initialize` installs.
fn memory() -> Result<MemVfsUtil, Failure> {
    // SAFETY: the worker is one thread: the one that installed it, and the
    // only one using SQLite.
    unsafe { MemVfsUtil::get() }.map_err(Failure::failed)
}

/// The backup file of the wallet, to keep: its snapshot made of its database,
/// contacts and what else the web keeps, sealed under its seed.
fn prepare_backup() -> Result<backups::Prepared, Failure> {
    backup_of(|db, making| backups::export(&Mem, db, making))
}

/// The full backup of the wallet, not encrypted, its seed in it: one file.
fn export_state_bundle() -> Result<backups::Bundle, Failure> {
    backup_of(|db, making| backups::export_bundle(&Mem, db, making))
}

/// What the wallet keeps, as `make` makes a backup of it: its database, as
/// one read of the open wallet sees it, its seed, contacts and the app file.
fn backup_of<T>(
    make: impl FnOnce(&[u8], &backups::Making<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let wallet = current_wallet()?;
    let (secret, birthday, session) = WORKER.with_borrow(|worker| {
        let secret = worker.secret.clone();
        (secret, worker.birthday, worker.donations.clone())
    });
    let secret = secret.ok_or_else(|| Failure::invalid(NO_WALLET))?;
    let contacts = kept_contacts()?;
    let store = donations::Store {
        file: donations_file()?,
        session: &session,
        now: now(),
    };
    let donations = store.text();
    let mut random = [0u8; 4 + 24];
    OsRng.try_fill_bytes(&mut random).map_err(Failure::failed)?;
    let (writer, nonce) = random.split_at(4);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let making = backups::Making {
        secret: &secret,
        network: wallet.network().name(),
        contacts: contacts.as_deref(),
        birthday,
        donations: donations.as_deref(),
        generation: u64::try_from(millis).map_err(Failure::failed)?,
        made_at: now(),
        writer: writer.try_into().map_err(Failure::failed)?,
        nonce: nonce.try_into().map_err(Failure::failed)?,
    };
    make(&wallet.database_bytes()?, &making)
}

/// The wallet of a backup file, installed where none is: verified whole
/// before anything is written.
async fn from_backup(
    phrase: String,
    network: Network,
    files: Vec<backups::Staged>,
    generation: u64,
    password: Option<String>,
    chain: Option<String>,
) -> Result<(), Failure> {
    let words = Zeroizing::new(phrase);
    check_closed()?;
    let phrase = Phrase::parse(&words)?;
    let restored = backups::restore(&Mem, &files, &phrase.seed(), network.name(), generation)?;
    install(phrase.into(), network, restored, password, chain).await
}

/// The wallet of a state bundle (the full backup file, not encrypted: its
/// seed is in it), installed where none is: verified whole before anything
/// is written. The network is the bundle's, a test network's only.
async fn from_state_bundle(
    bundle: String,
    password: Option<String>,
    chain: Option<String>,
) -> Result<(), Failure> {
    check_closed()?;
    let (secret, network, restored) = backups::restore_bundle(&Mem, &bundle)?;
    let profile = network.parse::<ChainProfile>().map_err(Failure::invalid)?;
    install(secret, Network::of(profile)?, restored, password, chain).await
}

/// The wallet `restored` installed as a wallet made here is: its `secret`
/// sealed under `password`, its contacts and donation provider
/// kept as the web keeps them. Never over a wallet there.
async fn install(
    secret: Secret,
    network: Network,
    restored: backups::Restored,
    password: Option<String>,
    chain: Option<String>,
) -> Result<(), Failure> {
    let password = password.map(Zeroizing::new);
    let seed = secret.seed();
    let storage = storage_mode()?;
    let wallet = match storage.as_ref() {
        Storage::Memory => {
            let util = memory()?;
            if util.contains(WALLET).map_err(Failure::failed)? {
                return Err(Failure::invalid(THERE_ALREADY));
            }
            util.import_db(WALLET, &restored.db)
                .map_err(Failure::failed)?;
            let wallet = Wallet::open_with_seed(Path::new(WALLET), &seed, Fetch)?;
            Network::of(wallet.network())?;
            wallet
        }
        Storage::Opfs(pool) => {
            let (metadata, exists) = persisted(pool)?;
            if exists || !matches!(metadata, Metadata::Absent) {
                return Err(Failure::invalid(THERE_ALREADY));
            }
            let created_at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .try_into()
                .map_err(Failure::failed)?;
            let password = password.as_deref().map(String::as_str).unwrap_or_default();
            let blob = metadata::Sealed::seal(&secret, network, password, created_at)?;
            metadata::save(SETTINGS, &blob, true)?;
            if let Err(error) = pool.import_db(WALLET, &restored.db) {
                storage.delete(SETTINGS)?;
                return Err(Failure::failed(error));
            }
            match open_seed_wallet(&seed) {
                Ok(wallet) => wallet,
                Err(error) => {
                    storage.delete(WALLET)?;
                    storage.delete(SETTINGS)?;
                    return Err(error);
                }
            }
        }
    };
    // Its vaults checked as the native restore checks them: a recovery this
    // build cannot carry on is no backup of it, and nothing stays installed.
    #[cfg(feature = "vaults")]
    if let Err(error) = licash_contracts::holder::validate_backup(&wallet, Path::new(WALLET)) {
        drop(wallet);
        storage.delete(WALLET)?;
        storage.delete(SETTINGS)?;
        return Err(Failure::invalid(format!("{error:#}")));
    }
    WORKER.with_borrow_mut(|worker| worker.opened(wallet, secret));
    // What the backup kept beside the database: apart from it, never failing it.
    if let Some(contacts) = &restored.contacts {
        let _ = keep_contacts(contacts);
    }
    if let Some(pin) = &restored.donations {
        let session = WORKER.with_borrow(|worker| worker.donations.clone());
        let store = donations::Store {
            file: donations_file()?,
            session: &session,
            now: now(),
        };
        let _ = store.put(pin);
    }
    if chain.is_some() {
        let _ = settings(chain, None).await;
    }
    Ok(())
}

/// The settings file donations are kept in, none for a wallet kept in memory.
fn donations_file() -> Result<Option<&'static str>, Failure> {
    Ok(matches!(storage_mode()?.as_ref(), Storage::Opfs(_)).then_some(SETTINGS))
}

/// [`now`] as the vault store counts it.
fn unix_now() -> i64 {
    i64::try_from(now()).unwrap_or(i64::MAX)
}

/// The time, in seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The contacts as kept: the value of the settings file's key, none if never
/// set.
fn kept_contacts() -> Result<Option<String>, Failure> {
    if matches!(storage_mode()?.as_ref(), Storage::Opfs(_)) {
        metadata::setting(SETTINGS, crate::contacts::KEY)
    } else {
        Ok(WORKER.with_borrow(|worker| worker.contacts_in_memory.clone()))
    }
}

fn keep_contacts(value: &str) -> Result<(), Failure> {
    if matches!(storage_mode()?.as_ref(), Storage::Opfs(_)) {
        return keep(crate::contacts::KEY, Some(value));
    }
    WORKER.with_borrow_mut(|worker| worker.contacts_in_memory = Some(value.to_owned()));
    Ok(())
}

/// Keep the setting `key` in the settings file, if the wallet has one.
fn keep(key: &str, value: Option<&str>) -> Result<(), Failure> {
    if matches!(storage_mode()?.as_ref(), Storage::Opfs(_)) {
        metadata::set_setting(SETTINGS, key, value)?;
    }
    Ok(())
}

/// The first block looked in for payments is `block`, or earlier than the
/// one kept: kept, as restoring from the words looks from there.
fn remember_birthday(block: u32) {
    let known = WORKER.with_borrow(|worker| worker.birthday);
    if known.is_some_and(|known| known <= block) {
        return;
    }
    // A failure to keep it costs only the line in the settings.
    let _ = keep("birthday", Some(&block.to_string()));
    WORKER.with_borrow_mut(|worker| worker.birthday = Some(block));
}

/// An Esplora of where the wallet reads Bitcoin.
fn chain_source() -> Result<Esplora<Fetch>, Failure> {
    let wallet = current_wallet()?;
    let base = WORKER.with_borrow(Worker::chain_base);
    Ok(Esplora::new(
        base.ok_or(Failure::NoChainSource)?,
        wallet.network(),
        Fetch,
    ))
}

/// Make sure the wallet looks for payments on Bitcoin, from the first block
/// it chooses once ([`onchain::begin`]), `from` or the birthday kept, else
/// the tip: kept as the wallet's birthday. Only the person's asking comes
/// here (a Bitcoin code, a restore naming a block, a reset), and the source
/// is asked what it serves first.
async fn watching(from: Option<u32>) -> Result<(), Failure> {
    let wallet = current_wallet()?;
    if wallet.silent_next()?.is_some() {
        return Ok(());
    }
    let (known, checked) = WORKER.with_borrow(|worker| (worker.birthday, worker.chain_checked));
    let birthday = from.or(known);
    let began = onchain::begin(&wallet, &chain_source()?, birthday, checked).await?;
    WORKER.with_borrow_mut(|worker| worker.chain_checked = true);
    if let Some(block) = began {
        birthday_learned(from.is_some() || known.is_some());
        remember_birthday(block);
    }
    Ok(())
}

/// A wallet restored from its words watches every fallback address its copy
/// may have handed out, and, if the person named a block, looks from there:
/// kept first, so that a source not answering now is asked again by the
/// rounds. Without a block, nothing looks at Bitcoin until a Bitcoin code is
/// asked for.
async fn restored(birthday: Option<u32>) -> Result<(), Failure> {
    let wallet = current_wallet()?;
    onchain::restored(&wallet)?;
    let Some(block) = birthday else { return Ok(()) };
    // The words of a wallet that looked already: look back from there.
    if wallet.silent_next()?.is_some() {
        onchain::rescan(&wallet, None, Some(block))?;
        remember_birthday(block);
        return Ok(());
    }
    remember_birthday(block);
    // The source may not be named, or not answer: the rounds begin it.
    let _ = watching(None).await;
    Ok(())
}

/// Look in blocks, a slice at a time: each with the wallet to itself, none
/// holding up a call for longer than a slice takes.
async fn catch_up(progress: Option<&js_sys::Function>) {
    if WORKER.with_borrow_mut(|worker| std::mem::replace(&mut worker.scanning, true)) {
        return;
    }
    let started = Instant::now();
    loop {
        let more = {
            let _busy = BUSY.lock().await;
            scan_step().await
        };
        if let Some(progress) = progress {
            let _ = progress.call0(&JsValue::NULL);
        }
        if !more || started.elapsed() >= SCAN_BUDGET {
            break;
        }
    }
    WORKER.with_borrow_mut(|worker| worker.scanning = false);
}

/// What a slice did.
struct Slice {
    scan: Scan,
    /// Blocks were looked in, and more are to look in now.
    more: bool,
    incoming: Option<Vec<Activity>>,
}

/// One slice of the look in blocks. Whether more are to look in now. Nothing
/// is asked of the chain's source unless the wallet looks for payments
/// already, or a restore named a block to look from.
async fn scan_step() -> bool {
    let Ok(wallet) = current_wallet() else {
        return false;
    };
    let (base, birthday, checked) =
        WORKER.with_borrow(|worker| (worker.chain_base(), worker.birthday, worker.chain_checked));
    let marker = wallet.silent_next().ok().flatten().is_some();
    if !marker && birthday.is_none() {
        return false;
    }
    // Nothing to read Bitcoin from.
    let Some(base) = base else { return false };
    let (filters, relayed) =
        WORKER.with_borrow_mut(|worker| (worker.filters(), worker.relayed.clone()));
    let chain = Esplora::new(base, wallet.network(), Fetch)
        .with_filters(filters)
        .with_relayed(relayed);
    let mut looked = WORKER.with_borrow_mut(|worker| std::mem::take(&mut worker.refunds_looked));
    let slice = slice_of(&wallet, &chain, (birthday, checked), &mut looked).await;
    let (learned, times) = match slice {
        Ok(_) => learn_times(&wallet, &chain).await,
        Err(_) => (false, HashMap::new()),
    };
    WORKER.with_borrow_mut(|worker| {
        worker.refunds_looked = looked;
        worker.times.extend(times);
        let before = worker.scan.as_ref().map(|s| (s.next, s.height, s.found));
        match slice {
            Ok(slice) => {
                worker.chain_checked = true;
                worker.health.chain = None;
                if let Some(incoming) = slice.incoming {
                    worker.incoming = incoming;
                }
                let after = (slice.scan.next, slice.scan.height, slice.scan.found);
                if before != Some(after) || slice.scan.found > 0 || learned {
                    worker.revision = worker.revision.saturating_add(1);
                }
                worker.scan = Some(slice.scan);
                slice.more
            }
            Err(why) => {
                // A source, a hub or a block not answering is how the
                // Bitcoin connection stands, not a problem to act on.
                let said = Some(why.to_string());
                if worker.health.chain != said {
                    worker.revision = worker.revision.saturating_add(1);
                }
                worker.health.chain = said;
                false
            }
        }
    })
}

async fn slice_of(
    wallet: &WebWallet,
    chain: &Esplora<Fetch>,
    (birthday, checked): (Option<u32>, bool),
    looked: &mut HashMap<String, u32>,
) -> Result<Slice, Failure> {
    // Asked what the source serves unless it was, and begun if the wallet
    // does not look yet: both before any block is looked in.
    if let Some(from) = onchain::begin(wallet, chain, birthday, checked).await? {
        birthday_learned(birthday.is_some());
        remember_birthday(from);
    }
    let birthday = WORKER.with_borrow(|worker| worker.birthday);
    let before = wallet.silent_next()?;
    let scan = onchain::scan(wallet, chain, birthday, onchain::SCAN_BATCH).await?;
    let caught_up = scan.next > scan.height;
    let mut incoming = None;
    if caught_up {
        // A server that cannot list its mempool is no failure of the scan.
        incoming = onchain::incoming(wallet, chain).await.ok();
        onchain::caught_up(wallet, chain, scan.height, looked).await;
    }
    // Progress, and not caught up: another slice now. The hubs' tweaks may
    // lag the chain, which the next round finds out.
    let more = !caught_up && before.is_none_or(|before| scan.next > before);
    Ok(Slice {
        scan,
        more,
        incoming,
    })
}

/// Learn the times of the blocks of the coins found whose time is not known,
/// for the history to place them among the rest: at most a few at a time,
/// the rest asked again on the next slice. Whether any was learned.
async fn learn_times(wallet: &WebWallet, chain: &Esplora<Fetch>) -> (bool, HashMap<u32, i64>) {
    let known = WORKER.with_borrow(|worker| worker.times.clone());
    let Ok(coins) = wallet.silent_coins() else {
        return (false, HashMap::new());
    };
    let mut heights: Vec<u32> = coins.iter().map(|c| c.height).collect();
    // And those of coins sent, which the history still shows.
    heights.extend(licash_mobile::sending::coin_heights(wallet.path()));
    heights.sort_unstable();
    heights.dedup();
    let mut learned = HashMap::new();
    for height in heights
        .into_iter()
        .filter(|h| !known.contains_key(h))
        .take(8)
    {
        if let Ok(time) = chain.time(height).await {
            learned.insert(height, time);
        }
    }
    // Kept for the next session; a cache never fails a round.
    if let Err(e) = licash_mobile::block_times::record(wallet.path(), &learned) {
        tracing::warn!("the block times learned are not written down: {e:#}");
    }
    (!learned.is_empty(), learned)
}

async fn dispatch(method: &str, args: Value) -> Result<Value, Failure> {
    macro_rules! calls {
        ($( $name:literal $changes:literal ( $($arg:ident : $ty:ty),* ) => $body:expr ; )*) => {
            match method {
                $( $name => {
                    #[derive(Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Args { $($arg: $ty),* }
                    let Args { $($arg),* } = args_of(args)?;
                    let answered = $body;
                    if $changes {
                        changed();
                    }
                    serialize(answered)
                } )*
                _ => Err(Failure::invalid("not in the web wallet")),
            }
        }
    }

    let w = || current_wallet();
    let providers = || WORKER.with_borrow(Worker::provider_list);
    let deploy = || WORKER.with_borrow(|worker| worker.deploy_hubs.clone());
    let nostr = || WORKER.with_borrow(|worker| worker.nostr.clone());
    // The vaults' calls, as their module answers them.
    #[cfg(feature = "vaults")]
    if crate::vault::dispatch::is_call(method) {
        let base = WORKER.with_borrow(Worker::chain_base);
        let opfs = matches!(storage_mode()?.as_ref(), Storage::Opfs(_));
        let (value, changes) = crate::vault::call(w()?, base, providers(), opfs, method, args)
            .await
            .expect("a contract call")?;
        if changes {
            changed();
        }
        return Ok(value);
    }
    calls! {
        "state" false () => WORKER.with_borrow(Worker::state);
        "configure" true (hubs: Vec<String>, providers: Vec<String>, relays: Option<Vec<String>>, chain: Option<String>, cdn: Option<String>) =>
            configure(hubs, providers, relays.unwrap_or_default(), chain, cdn)?;
        "create" true (network: Network, password: Option<String>) =>
            make_wallet(network, password, None)?;
        "restore" true (network: Network, words: String, password: Option<String>, birthday: Option<u32>) => {
            make_wallet(network, password, Some(words))?;
            restored(birthday).await?;
        };
        "unlock" true (password: String) => unlock(password)?;
        "give_up_notes" true () => give_up_notes().await?;
        "lock" true () => {
            w()?;
            if matches!(storage_mode()?.as_ref(), Storage::Memory) {
                return Err(Failure::invalid("a memory wallet cannot be locked"));
            }
            WORKER.with_borrow_mut(Worker::close);
        };
        "erase" true (confirm: String) => {
            if confirm != "erase" { return Err(Failure::invalid("type erase to confirm")); }
            let storage = storage_mode()?;
            // The wallets of its identities go with it.
            let codes = current_wallet()
                .ok()
                .and_then(|wallet| wallet.codes().ok())
                .map_or_else(Vec::new, |codes| codes.into_iter().map(|c| c.index).collect());
            WORKER.with_borrow_mut(Worker::close);
            storage.delete_codes(WALLET, &codes)?;
            storage.delete(SETTINGS)?;
            storage.delete(WALLET)?;
        };
        "settings" false (chain: Option<String>, cdn: Option<String>) => settings(chain, cdn).await?;
        "wake" false () => ();
        // Asked again from a connection's retry: the hubs are asked what they
        // serve in the round that follows, not after ten minutes.
        "refresh" false () => WORKER.with_borrow_mut(|worker| {
            worker.relearned = None;
            worker.checking = true;
            worker.revision = worker.revision.saturating_add(1);
        });
        // Changing: once shown they are no longer due, and the view asks again.
        "words" true () => {
            w()?.finish_setup();
            let words = WORKER
                .with_borrow(|worker| worker.secret.clone())
                .ok_or_else(|| Failure::invalid(NO_WALLET))?
                .words()
                .map(|phrase| phrase.words().to_string())
                .ok_or_else(|| Failure::invalid(licash_wallet::NO_WORDS))?;
            words_shown();
            words
        };
        "has_words" false () => WORKER.with_borrow(|worker| {
            worker.secret.as_ref().is_some_and(|secret| secret.words().is_some())
        });
        "words_due" false () => WORKER.with_borrow(|worker| worker.words_due);
        // The wallet began looking from a block after the words were shown: the
        // page tells the person once to write it down, then says it did.
        "birthday_due" false () => WORKER.with_borrow(|worker| worker.birthday_note == metadata::Note::Due);
        "birthday_noted" true () => birthday_noted();
        "hubs" false () => ops::hubs(w()?.as_ref())?;
        "add_hub" true (url: String) => trust_hub(&url, true).await?;
        "remove_hub" true (url: String) => ops::remove_hub(w()?.as_ref(), &url)?;
        // What the hub serves now, as `add_hub` asks it: the web wallet's hubs
        // are never passed over for not having answered, so none is resting.
        "relearn_hub" true (url: String) => trust_hub(&url, false).await?;
        // What the hub says of itself now, trusted or not, nothing kept.
        "hub_says" false (url: String) => {
            let wallet = w()?;
            let url = hub_url(&url)?;
            Hub::of(url.clone(), &wallet.hub_info(&url).await?, wallet.network())
        };
        "hub_resting_ms" false (url: String) => { let _ = url; None::<u64> };
        "hub_answers_ms" false (url: String) => WORKER.with_borrow(|worker| worker.hub_answers_ms(&url));
        "fees_raised" false () => fees::raised(w()?.as_ref())?;
        "approve_fees" true (hub: String, charged: licash_mobile::Fees) => {
            let tip = WORKER.with_borrow(Worker::known_tip);
            fees::approve(w()?.as_ref(), Path::new(WALLET), tip, &hub, charged)?
        };
        "logs" false () => weblog::LOG.recent();
        "export_logs" false () => export_logs();
        "discover_hubs" false () => ops::discover(w()?.as_ref(), &deploy(), &providers(), &nostr(), &[]).await;
        "find_hubs" false (relays: Vec<String>) => {
            let hubs = ops::discover(w()?.as_ref(), &deploy(), &providers(), &nostr(), &relays).await;
            json!({ "hubs": hubs, "silent": 0, "silent_onion": 0 })
        };
        // The ways in and out of a hub added, from the providers last asked.
        "hub_ways" false (url: String) => ops::hub_ways_of(w()?.as_ref(), &nostr(), &hub_url(&url)?)?;
        "balance" false () => ops::balance(w()?.as_ref())?;
        "history" false () => {
            let times = WORKER.with_borrow(|worker| worker.times.clone());
            crate::history::history(w()?.as_ref(), &times)?
        };
        "details" false (kind: Kind, id: String) => {
            let tip = WORKER.with_borrow(|worker| {
                let scanned = worker.scan.as_ref().map_or(0, |s| s.height);
                scanned.max(worker.tip)
            });
            crate::history::details(w()?.as_ref(), kind, id, tip)?
        };
        // The payment `id` made, to hand its payee again.
        "handover" false (id: String) => {
            serde_json::to_string(&w()?.payment(&id)?).map_err(Failure::failed)?
        };
        "notes_of" false (kind: Kind, id: String) => crate::history::notes_of(w()?.as_ref(), kind, id)?;
        "contacts" false () => crate::contacts::list(kept_contacts()?.as_deref())?;
        "contacts_of" false (lines: Vec<Activity>) =>
            crate::contacts::of_lines(w()?.as_ref(), kept_contacts()?.as_deref(), &lines)?;
        "contact_of" false (code: String) => crate::contacts::of_code(kept_contacts()?.as_deref(), &code)?;
        "save_contact" true (name: String, code: String) => {
            let (contact, value) = crate::contacts::save(w()?.as_ref(), kept_contacts()?.as_deref(), &name, &code)?;
            keep_contacts(&value)?;
            contact
        };
        "remove_contact" true (name: String) => {
            if let Some(value) = crate::contacts::remove(kept_contacts()?.as_deref(), &name)? {
                keep_contacts(&value)?;
            }
        };
        "stats" false () => {
            let times = WORKER.with_borrow(|worker| worker.times.clone());
            let wallet = w()?;
            #[cfg(feature = "vaults")]
            let tip = crate::vault::vaults().tip(wallet.as_ref());
            #[cfg(not(feature = "vaults"))]
            let tip = 0;
            crate::stats::stats(wallet.as_ref(), &times, tip)?
        };
        "balance_over" false (instants: Vec<i64>) => {
            let times = WORKER.with_borrow(|worker| worker.times.clone());
            let wallet = w()?;
            #[cfg(feature = "vaults")]
            let tip = crate::vault::vaults().tip(wallet.as_ref());
            #[cfg(not(feature = "vaults"))]
            let tip = 0;
            crate::stats::balance_over(wallet.as_ref(), &times, tip, instants)?
        };
        "balance_samples" false () => crate::stats::samples(w()?.as_ref())?;
        "holdings" false () => licash_mobile::holdings::holdings(w()?.as_ref()).map_err(Failure::from)?;
        "visited" false () => licash_mobile::holdings::visited(w()?.as_ref()).map_err(Failure::from)?;
        "notes" false () => licash_mobile::holdings::notes(w()?.as_ref()).map_err(Failure::from)?;
        "cold" false () => cold::show(w()?.as_ref())?;
        "set_cold" true (key: String, script: Option<String>, threshold: u64, keep: u64, max_fee_percent: f64, birthday: Option<u32>, privacy: Option<bool>) => {
            // Looked for from where the chain stands, unless a block is named.
            let birthday = match birthday {
                Some(block) => block,
                None => licash_wallet::Blocks::height(&chain_source()?).await.map_err(Failure::unavailable)?,
            };
            let wallet = w()?;
            let rules = licash_mobile::cold::rules_of(wallet.as_ref(), threshold, keep, max_fee_percent, privacy.unwrap_or(false))
                .map_err(Failure::from)?;
            cold::set(wallet.as_ref(), &key, script, rules, birthday)?
        };
        "clear_cold" true () => cold::clear(w()?.as_ref())?;
        "run_cold" true () => cold::run(w()?.as_ref(), &chain_source()?, &providers()).await?;
        "pairing_code" false () => devices::pairing_code(w()?.as_ref())?;
        "export_hub" true (hub: String, code: String) => devices::export_hub(w()?.as_ref(), hub, &code)?;
        "exported_hubs" false () => devices::exported_hubs(w()?.as_ref())?;
        "unfreeze_hub" true (hub: String) => devices::unfreeze_hub(w()?.as_ref(), &hub)?;
        // Backups at the hubs: written by the rounds unless turned off.
        "hub_backups" false () => hubbackups::enabled(w()?.as_ref())?;
        "set_hub_backups" true (on: bool) => hubbackups::set_enabled(w()?.as_ref(), on)?;
        "hub_backup_status" false () => hubbackups::status(w()?.as_ref())?;
        "restore_from_hubs" true (urls: Vec<String>) =>
            hubbackups::restore(w()?.as_ref(), &urls, now()).await?;
        "bridges" false () => licash_mobile::bridges::list(w()?.as_ref()).map_err(Failure::from)?;
        // The wallet's own choice, kept: asked nothing of the network where a bridge is kept.
        "adopt_bridge" true (relays: Vec<String>) => {
            let wallet = w()?;
            let found = if wallet.bridges()?.is_empty() {
                let answered = nostr().bridges(wallet.as_ref(), &relays).await?;
                crate::bridges::found(wallet.as_ref(), answered)?
            } else {
                Vec::new()
            };
            licash_mobile::bridges::adopt(wallet.as_ref(), &found, || OsRng.next_u32()).await.map_err(Failure::from)?
        };
        "add_bridge" true (url: String, pairing: Option<String>, allow_http: bool) =>
            licash_mobile::bridges::add(w()?.as_ref(), &url, pairing, allow_http, || OsRng.next_u32()).await.map_err(Failure::from)?;
        "remove_bridge" true (url: String) => w()?.remove_bridge(&url)?;
        "set_bridge_rules" true (url: String, rules: Option<licash_mobile::bridges::TopUpRules>) =>
            licash_mobile::bridges::set_rules(w()?.as_ref(), &url, rules).map_err(Failure::from)?;
        "bridge_account" false (url: String) =>
            licash_mobile::bridges::account(w()?.as_ref(), &url).await.map_err(Failure::from)?;
        "connect_app" true (url: String, terms: licash_mobile::bridges::AppTerms) =>
            licash_mobile::bridges::connect(w()?.as_ref(), &url, terms).await.map_err(Failure::from)?;
        "revoke_app" true (url: String, key: String) =>
            licash_mobile::bridges::revoke(w()?.as_ref(), &url, &key).await.map_err(Failure::from)?;
        "bridge_address" true (url: String, name: Option<String>) =>
            licash_mobile::bridges::address(w()?.as_ref(), &url, name).await.map_err(Failure::from)?;
        "bridge_zap_key" true (url: String, key: Option<String>) =>
            licash_mobile::bridges::zap_key(w()?.as_ref(), &url, key).await.map_err(Failure::from)?;
        "top_up_bridge" true (url: String, amount_msat: u64, max_fee_msat: Option<u64>) =>
            licash_mobile::bridges::top_up(w()?.as_ref(), &url, amount_msat, max_fee_msat).await.map_err(Failure::from)?;
        "withdraw_bridge" true (url: String, amount_msat: u64) =>
            licash_mobile::bridges::withdraw(w()?.as_ref(), &url, amount_msat).await.map_err(Failure::from)?;
        "top_up_bridges" true () =>
            licash_mobile::bridges::top_up_all(w()?.as_ref()).await.map_err(Failure::from)?;
        "dust" false () => licash_mobile::dust::list(w()?.as_ref()).await.map_err(Failure::from)?;
        "donate_dust" true (place: licash_mobile::dust::DustPlace, url: String, amount_msat: u64) =>
            licash_mobile::dust::donate(w()?.as_ref(), place, &url, amount_msat).await.map_err(Failure::from)?;
        "export_bridge" true (url: String) =>
            licash_mobile::bridges::export(w()?.as_ref(), &url).await.map_err(Failure::from)?;
        "import_notes" true (export: String) =>
            licash_mobile::bridges::import(w()?.as_ref(), &export).map_err(Failure::from)?;
        "imported_notes" false () => licash_mobile::bridges::imported(w()?.as_ref()).map_err(Failure::from)?;
        "discard_imported" true (source: String) => {
            // Nothing claims imported notes here: the web wallet runs no recovery.
            let gone = w()?.discard_imported_over(&source, &std::collections::HashSet::new())?;
            licash_mobile::bridges::count(gone)
        };
        "move_offers" false (from: String, to: String, amount_msat: Option<u64>) =>
            moves::offers(w()?.as_ref(), &providers(), &from, &to, amount_msat).await?;
        "move_notes" true (offers: Vec<MoveQuote>) => moves::take(w()?.as_ref(), &offers).await?;
        "payout_quote" false (address: String, amount: Option<u64>, hub: Option<String>) =>
            payouts::quote(w()?.as_ref(), &providers(), &address, amount, hub).await?;
        "payout_offers" false (address: String, amount: Option<u64>, hub: Option<String>) =>
            payouts::offers(w()?.as_ref(), &providers(), &address, amount, hub).await?;
        "payout_range" false (address: String, hub: Option<String>) =>
            payouts::range(w()?.as_ref(), &providers(), &address, hub).await?;
        "pay_out" true (quote: PayoutQuote) => {
            // Its provider's coin is claimed through the chain source: none, nothing paid.
            chain_source()?;
            payouts::pay_out(w()?.as_ref(), &quote).await?
        };
        "backup_file_most" false () => snapshot_most();
        "prepare_backup" false (present: Value, force: bool, others: Vec<backups::Staged>) => {
            // Each file is written once, under a name of its own: nothing is asked of the folder.
            let _ = (present, force, others);
            prepare_backup()?
        };
        "backup_published" true (generation: u64) => { let _ = generation; };
        "find_backup" false (phrase: String, network: Network, files: Vec<backups::Staged>) => {
            let phrase = Zeroizing::new(phrase);
            let seed = Phrase::parse(&phrase)?.seed();
            backups::find(&Mem, &files, &seed, network.name())?
        };
        "state_bundle_most" false () => snapshot_most();
        "export_state_bundle" false () => export_state_bundle()?;
        "from_state_bundle" true (bundle: String, password: Option<String>, chain: Option<String>) =>
            from_state_bundle(bundle, password, chain).await?;
        "from_backup" true (phrase: String, network: Network, files: Vec<backups::Staged>, generation: u64, password: Option<String>, chain: Option<String>) =>
            from_backup(phrase, network, files, generation, password, chain).await?;
        "silent_address" true () => {
            // Found once the wallet looks from here: as asking for a Bitcoin code begins it.
            watching(None).await?;
            w()?.silent_keys().address().to_string()
        };
        "donation_address" false () => {
            let session = WORKER.with_borrow(|worker| worker.donations.clone());
            let file = donations_file()?;
            let store = donations::Store { file, session: &session, now: now() };
            donations::address(w()?.as_ref(), &store, &providers()).await?
        };
        "keep_donation_address" true (lnurl: String) => {
            let session = WORKER.with_borrow(|worker| worker.donations.clone());
            let file = donations_file()?;
            let store = donations::Store { file, session: &session, now: now() };
            donations::keep(w()?.as_ref(), &store, &lnurl).await?
        };
        "buy_donation_address" true (lnurl: String, max_fee_msat: u64) => {
            let session = WORKER.with_borrow(|worker| worker.donations.clone());
            let file = donations_file()?;
            let store = donations::Store { file, session: &session, now: now() };
            donations::buy(w()?.as_ref(), &store, &lnurl, max_fee_msat).await?
        };
        "bitcoin_code" true (amount: Option<u64>) => {
            watching(None).await?;
            onchain::bitcoin_code(w()?.as_ref(), amount)?
        };
        "move_to_licash" true () => {
            let wallet = w()?;
            onchain::move_to_licash(wallet.as_ref(), &chain_source()?, &providers(), unix_now(), None, None).await?
        };
        // The web wallet does not tell coins cashed out to itself from others:
        // it moves the largest of all but those a vault will deposit, as
        // `move_to_licash` does.
        "move_largest_to_licash" true () => {
            let wallet = w()?;
            onchain::move_to_licash(wallet.as_ref(), &chain_source()?, &providers(), unix_now(), None, None).await?
        };
        // The one coin the user names (`txid:vout`), whole, moved to notes
        // as `move_to_licash` does, though it be the one held back for fees,
        // at the hub named if one is.
        "move_coin_to_licash" true (coin: String, hub: Option<String>) => {
            let wallet = w()?;
            onchain::move_to_licash(wallet.as_ref(), &chain_source()?, &providers(), unix_now(), Some(&coin), hub.as_deref()).await?
        };
        // What moving that coin costs, as `move_coin_to_licash` would ask it.
        "move_coin_fee" false (coin: String, hub: Option<String>) => {
            let wallet = w()?;
            onchain::move_fee(wallet.as_ref(), &chain_source()?, &providers(), unix_now(), &coin, hub.as_deref()).await?
        };
        // One coin on Bitcoin sent whole to an address, no hub asked
        // (`licash_mobile::sending`): the coins free to send, what sending one
        // costs, and the send. A send that cannot be broadcast now answers
        // `sent: false` and is broadcast again by the rounds.
        "sendable_coins" false () => {
            let tip = WORKER.with_borrow(Worker::known_tip).unwrap_or(0);
            sending::sendable(w()?.as_ref(), unix_now(), tip)?
        };
        "coin_send_quote" false (coin: String, to: String) =>
            sending::quote(w()?.as_ref(), &chain_source()?, unix_now(), &coin, &to).await?;
        "send_coin" true (coin: String, to: String, fee_rate: f64) =>
            sending::send(w()?.as_ref(), &chain_source()?, unix_now(), &coin, &to, fee_rate).await?;
        // What speeding up a send or a deposit's refund still on its way
        // costs (the activity's id), and the speeding up: made again, in its
        // place, broadcast as a send is.
        "speed_up_quote" false (id: String) =>
            sending::speed_up_quote(w()?.as_ref(), &chain_source()?, &id).await?;
        "speed_up" true (id: String, fee_rate: f64) =>
            sending::speed_up(w()?.as_ref(), &chain_source()?, &id, fee_rate).await?;
        // The wallet's own address on Bitcoin, to cash notes out to: looked at
        // from now on, as for a Bitcoin code.
        "bitcoin_address" false () => {
            watching(None).await?;
            w()?.fallback_address()?.to_string()
        };
        "birthday" false () => WORKER.with_borrow(|worker| worker.birthday);
        "rescan_chain" true (from: Option<u32>) => {
            // Asking to look again is asking to look: a wallet that never did
            // begins, from the block named else the tip.
            watching(from).await?;
            let birthday = WORKER.with_borrow(|worker| worker.birthday);
            let looking = onchain::rescan(w()?.as_ref(), birthday, from)?;
            if let Some(block) = looking {
                remember_birthday(block);
                WORKER.with_borrow_mut(|worker| worker.scan = None);
            }
            looking
        };
        "payment_code" false (amount_msat: Option<u64>) => ops::payment_code(w()?.as_ref(), amount_msat)?;
        "scanned" false (text: String) => {
            let wallet = w()?;
            scanned(wallet.as_ref(), wallet.target(&text)?)?
        };
        // Bearer notes: their animated QR codes, read by the worker as the
        // view cannot hold the reader.
        "bearer_scan" false (text: String) =>
            WORKER.with_borrow(|worker| worker.bearer_scan.read(text));
        "bearer_scan_reset" false () => WORKER.with_borrow(|worker| worker.bearer_scan.reset());
        "bearer_frames" false (text: String) => licash_mobile::bearers::bearer_frames(text).map_err(Failure::from)?;
        "bearer_frame_ms" false () => licash_mobile::bearers::bearer_frame_ms();
        "quote_bearer" false (hub: Option<String>, amount_msat: u64) =>
            bearers::quote(w()?.as_ref(), hub.as_deref(), amount_msat).map_err(Failure::from)?;
        "make_bearer" true (hub: Option<String>, amount_msat: u64) =>
            bearers::make(w()?.as_ref(), hub.as_deref(), amount_msat).await.map_err(Failure::from)?;
        "take_bearer" true (text: String, trust: bool) => {
            let wallet = w()?;
            let taken = bearers::take(wallet.as_ref(), &text, trust).await.map_err(Failure::from)?;
            let _ = wallet.refresh().await;
            taken
        };
        "bearer_drop" false (id: String) => {
            let wallet = w()?;
            let note = wallet.bearer_to_drop(&id)?;
            let relays = crate::nostr_ops::drop_relays(wallet.as_ref(), &note)?;
            if relays.is_empty() {
                Err(Failure::invalid("its hub names no relay this page reaches"))?;
            }
            let took = crate::nostr_ops::leave_drop(&note, &relays).await?;
            let expires_at = now() + licash_nostr::mailbox::DROP_KEPT.as_secs();
            bearers::drop_code(&note, &took, expires_at).map_err(Failure::from)?
        };
        "open_bearer_drop" false (text: String) => {
            let wallet = w()?;
            let drop: licash_wallet::BearerDrop = text.parse()?;
            drop.check(wallet.network())?;
            let relays = crate::mail::usable(drop.relays().to_vec());
            if relays.is_empty() {
                Err(Failure::invalid("the relays of this code cannot be reached from a browser"))?;
            }
            let contents = crate::nostr_ops::read_drop(&drop, &relays).await?;
            bearers::drop_opened(wallet.as_ref(), &drop, &contents).map_err(Failure::from)?
        };
        "recover_bearer" true (id: String) => {
            let wallet = w()?;
            let taken = bearers::recover(wallet.as_ref(), &id).await.map_err(Failure::from)?;
            let _ = wallet.refresh().await;
            taken
        };
        "bearers" false () => bearers::list(w()?.as_ref()).map_err(Failure::from)?;
        "check_bearers" true () => bearers::check(w()?.as_ref()).await.map_err(Failure::from)?;
        "pay_quote" false (code: String, amount_msat: Option<u64>) => ops::pay_quote(w()?.as_ref(), &code, amount_msat)?;
        "pay_all_quote" false (code: String) => ops::pay_all_quote(w()?.as_ref(), &code)?;
        // The web wallet pays at a hub the code names, never after a swap: one
        // way, through no provider.
        "pay_fee" false (code: String, amount_msat: Option<u64>) =>
            offers::fee(w()?.as_ref(), &code, amount_msat)?;
        "pay_offers" false (code: String, amount_msat: Option<u64>) =>
            offers::direct(ops::pay_quote(w()?.as_ref(), &code, amount_msat)?);
        "choose_pay_offer" false (code: String, amount_msat: Option<u64>, provider: String) => {
            ops::pay_quote(w()?.as_ref(), &code, amount_msat)?;
            Err::<(), _>(offers::no_swap(&provider))?
        };
        "pay" true (code: String, amount_msat: Option<u64>, note: Option<String>, share: Option<u32>, max_fee_msat: u64) =>
            ops::pay(w()?.as_ref(), &code, amount_msat, note, share, max_fee_msat).await?;
        "receive" true (payment: String, trust: bool) => ops::receive(w()?.as_ref(), &payment, trust).await?;
        "collect" true () => {
            let (received, errors, looked) = ops::collect(w()?.as_ref(), &nostr()).await?;
            let problem = (!errors.is_empty()).then(|| errors.join("\n"));
            WORKER.with_borrow_mut(|worker| {
                worker.problem = problem;
                worker.health.apply(looked);
            });
            received
        };
        "invoice_quote" false (text: String) => {
            let wallet = w()?;
            let invoice = wallet.read_invoice(&text)?;
            ops::invoice_offers(wallet.as_ref(), &providers(), &invoice).await?
                .into_iter().next().ok_or_else(|| Failure::invalid(ops::NO_PAYER))?
        };
        "invoice_offers" false (text: String) => {
            let wallet = w()?;
            ops::invoice_offers(wallet.as_ref(), &providers(), &wallet.read_invoice(&text)?).await?
        };
        "pay_invoice_via" true (text: String, hub: String, provider: String, max_fee_msat: u64, lock_fee_msat: u64, lightning_address: Option<String>) => {
            let wallet = w()?;
            let providers = providers();
            let provider = http_url(&provider)?;
            if !providers.contains(&provider) {
                return Err(Failure::invalid("provider is not configured in the web wallet"));
            }
            ops::pay_invoice(wallet.as_ref(), &providers, &wallet.read_invoice(&text)?, &hub,
                &provider, (Msat::from_msat(max_fee_msat), Msat::from_msat(lock_fee_msat)), lightning_address.as_deref()).await?
        };
        "provider_takes_lightning" false () => ops::takes_lightning(w()?.as_ref(), &providers()).await?;
        "ask_invoice" true (amount_msat: u64, memo: Option<String>) =>
            ops::ask_invoice(w()?.as_ref(), &providers(), Msat::from_msat(amount_msat), memo, false, None).await?;
        "ask_invoice_for" true (invoiced_msat: u64, memo: Option<String>) =>
            ops::ask_invoice(w()?.as_ref(), &providers(), Msat::from_msat(invoiced_msat), memo, true, None).await?;
        "ask_code_invoice_for" true (index: u32, invoiced_msat: u64, memo: Option<String>) =>
            ops::ask_invoice(w()?.as_ref(), &providers(), Msat::from_msat(invoiced_msat), memo, true, Some(index)).await?;
        "follow_code_invoice" true (index: u32, hash: String) => {
            let wallet = w()?;
            ops::invoice_now(wallet.as_ref(), wallet.follow_code_invoice(index, &hash).await, Some(index))?
        };
        "codes" false () => identities::codes(w()?.as_ref())?;
        "add_code" true (label: String) => identities::add_code(w()?.as_ref(), &label).await?;
        "extra_code" false (index: u32, amount_msat: Option<u64>) =>
            identities::extra_code(w()?.as_ref(), index, amount_msat)?;
        "follow_invoice" true (hash: String) => {
            let wallet = w()?;
            ops::invoice_now(wallet.as_ref(), wallet.follow_invoice(&hash).await, None)?
        };
        "receipt_action" true (request: String) => w()?.receipt_app_action(&request).await?;
        "lnurl_pay" false (text: String) => LnurlPay::from(w()?.lnurl_pay_request(&text).await?);
        "lnurl_invoice" false (pay: LnurlPay, amount_msat: u64) =>
            w()?.lnurl_invoice(&pay.into(), Msat::from_msat(amount_msat)).await?;
    }
}
