//! Single-worker lifecycle and JSON dispatch.

use std::{cell::RefCell, path::Path, rc::Rc};

use licash::{address::OwnerKeys, spend::ChainProfile};
use licash_wallet::{Msat, Wallet};
use rand_core::{OsRng, RngCore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sqlite_wasm_rs::{MemVfsUtil, WasmOsCallback};
use sqlite_wasm_vfs::sahpool::{self, OpfsSAHPoolCfgBuilder, OpfsSAHPoolUtil};
use tokio::sync::Mutex;
use wasm_bindgen::prelude::*;
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

use crate::{
    fetch::Fetch,
    health::Health,
    metadata::{self, Metadata, Stored},
    nostr_ops::Nostr,
    operations::{self as ops, WebWallet},
    views::*,
};

const WALLET: &str = "/licash/wallet.sqlite";
const SETTINGS: &str = "/licash/web.sqlite";
const NO_WALLET: &str = "no wallet is open";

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

    fn delete(&self, path: &str) -> Result<(), Failure> {
        for file in [format!("{path}-journal"), path.to_owned()] {
            match self {
                Self::Memory => MemVfsUtil::<WasmOsCallback>::new().delete_db(&file),
                Self::Opfs(pool) => {
                    if pool.exists(&file).map_err(Failure::failed)? {
                        pool.delete_db(&file).map_err(Failure::failed)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Worker {
    storage: Option<Rc<Storage>>,
    wallet: Option<Rc<WebWallet>>,
    // The persistent wallet database deliberately has no seed column value.
    // Keep the unsealed seed for the explicit words reveal while unlocked.
    seed: Option<Zeroizing<[u8; 32]>>,
    deploy_hubs: Vec<String>,
    deploy_providers: Vec<String>,
    user_providers: Vec<String>,
    // What Nostr found or took, while a wallet is open.
    nostr: Rc<Nostr>,
    problem: Option<String>,
    // How the hubs and relays answered, as the connections say.
    health: Health,
    // A refresh was asked and its round has not finished.
    checking: bool,
    revision: u64,
    relearned: Option<Instant>,
}

impl Worker {
    fn provider_list(&self) -> Vec<String> {
        // The person's, the deploy's, then those announced on Nostr.
        let known = merge_providers(&self.user_providers, &self.deploy_providers);
        merge_providers(&known, &self.nostr.providers())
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
        json!({
            "open": network.is_some(), "network": network, "chain": null, "tor": false,
            "scan": null, "incoming": [], "problem": problem,
            "connections": self.health.connections(&hubs), "checking": self.checking,
            "revision": self.revision, "stored": stored,
        })
    }

    fn opened(&mut self, wallet: WebWallet, seed: Zeroizing<[u8; 32]>, settings: Vec<String>) {
        self.wallet = Some(Rc::new(wallet));
        self.seed = Some(seed);
        self.user_providers = settings;
        self.forget_looks();
    }

    fn close(&mut self) {
        self.wallet = None;
        self.seed = None;
        self.user_providers.clear();
        self.forget_looks();
    }

    /// Forget what the rounds of the wallet that was open found.
    fn forget_looks(&mut self) {
        self.problem = None;
        self.relearned = None;
        self.health.forget();
        self.checking = false;
        self.nostr.reset();
    }
}

thread_local! {
    static WORKER: RefCell<Worker> = RefCell::default();
}
static BUSY: Mutex<()> = Mutex::const_new(());

fn persisted(pool: &OpfsSAHPoolUtil) -> Result<(Metadata, bool), Failure> {
    let settings = pool.exists(SETTINGS).map_err(Failure::failed)?;
    let wallet = pool.exists(WALLET).map_err(Failure::failed)?;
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
    // Initialize SQLite's built-in memory VFS before making OPFS default.
    unsafe { sqlite_wasm_rs::sqlite3_initialize() };
    let cfg = OpfsSAHPoolCfgBuilder::new()
        .directory("licash")
        .clear_on_init(false)
        .build();
    let storage = match sahpool::install::<WasmOsCallback>(&cfg, true).await {
        Ok(pool) => Storage::Opfs(pool),
        Err(_) => Storage::Memory,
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
pub async fn call(method: String, args: JsValue) -> Result<JsValue, JsValue> {
    let _busy = BUSY.lock().await;
    let result = match from_js(&args) {
        Ok(args) => dispatch(&method, args).await,
        Err(error) => Err(error),
    };
    result
        .map(|value| to_js(&value))
        .map_err(|error| to_js(&error.json()))
}

#[wasm_bindgen]
pub async fn round() {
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
}

const WRONG_WORDS: &str = "these words are not this wallet's: erase it first";

fn check_closed() -> Result<(), Failure> {
    if current_wallet().is_ok() {
        return Err(Failure::invalid("a wallet is already open"));
    }
    Ok(())
}

fn open_seed_wallet(seed: &[u8; 32]) -> Result<WebWallet, Failure> {
    // Refuse mainnet and the wrong owner before the SDK opens read/write.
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
    drop(conn);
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
    let seed = match words.as_deref() {
        Some(words) => metadata::seed_of(words)?,
        None => {
            let mut seed = Zeroizing::new([0; 32]);
            OsRng
                .try_fill_bytes(seed.as_mut())
                .map_err(Failure::failed)?;
            seed
        }
    };
    let (wallet, settings) = match storage.as_ref() {
        Storage::Memory => (
            Wallet::create(Path::new(WALLET), &seed, network.profile(), Fetch)?,
            Vec::new(),
        ),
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
            let blob = metadata::Sealed::seal(&seed, network, password, created_at)?;
            let settings = if create_metadata {
                Vec::new()
            } else {
                metadata::providers(SETTINGS, None)?
            };
            metadata::save(SETTINGS, &blob, create_metadata)?;
            let wallet = match existing {
                Some(wallet) => wallet,
                None => {
                    Wallet::create_without_seed(Path::new(WALLET), &seed, network.profile(), Fetch)?
                }
            };
            (wallet, settings)
        }
    };
    WORKER.with_borrow_mut(|worker| worker.opened(wallet, seed, settings));
    Ok(())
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
    let seed = blob.unseal(&password)?;
    let settings = metadata::providers(SETTINGS, None)?;
    let wallet = if exists {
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
    WORKER.with_borrow_mut(|worker| worker.opened(wallet, seed, settings));
    Ok(())
}

fn configure(
    hubs: Vec<String>,
    providers: Vec<String>,
    relays: Vec<String>,
) -> Result<(), Failure> {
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
        worker.nostr.set_relays(relays);
    });
    Ok(())
}

fn settings(providers: Option<Vec<String>>) -> Result<Value, Failure> {
    current_wallet()?;
    if let Some(providers) = providers {
        let providers = providers
            .iter()
            .map(|u| http_url(u))
            .collect::<Result<Vec<_>, _>>()?;
        if matches!(storage_mode()?.as_ref(), Storage::Opfs(_)) {
            metadata::providers(SETTINGS, Some(&providers))?;
        }
        WORKER.with_borrow_mut(|worker| worker.user_providers = providers);
        changed();
    }
    Ok(WORKER.with_borrow(|worker| json!({"providers": worker.user_providers})))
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
    calls! {
        "state" false () => WORKER.with_borrow(Worker::state);
        "configure" true (hubs: Vec<String>, providers: Vec<String>, relays: Option<Vec<String>>) =>
            configure(hubs, providers, relays.unwrap_or_default())?;
        "create" true (network: Network, password: Option<String>) => make_wallet(network, password, None)?;
        "restore" true (network: Network, words: String, password: Option<String>) => make_wallet(network, password, Some(words))?;
        "unlock" true (password: String) => unlock(password)?;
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
            WORKER.with_borrow_mut(Worker::close);
            storage.delete(SETTINGS)?;
            storage.delete(WALLET)?;
        };
        "settings" false (providers: Option<Vec<String>>) => settings(providers)?;
        "providers" false () => providers();
        "wake" false () => ();
        // Asked again from a connection's retry: the hubs are asked what they
        // serve in the round that follows, not after ten minutes.
        "refresh" false () => WORKER.with_borrow_mut(|worker| {
            worker.relearned = None;
            worker.checking = true;
            worker.revision = worker.revision.saturating_add(1);
        });
        "words" false () => WORKER.with_borrow(|worker| {
            let seed = worker.seed.as_ref().ok_or_else(|| Failure::invalid(NO_WALLET))?;
            metadata::words(seed)
        })?;
        "hubs" false () => ops::hubs(w()?.as_ref())?;
        "add_hub" true (url: String) => {
            let wallet = w()?;
            let url = hub_url(&url)?;
            Hub::of(url.clone(), &wallet.add_hub(&url).await?, wallet.network())
        };
        "discover_hubs" false () => ops::discover(w()?.as_ref(), &deploy(), &nostr(), &[]).await;
        "find_hubs" false (relays: Vec<String>) =>
            ops::discover(w()?.as_ref(), &deploy(), &nostr(), &relays).await;
        "balance" false () => ops::balance(w()?.as_ref())?;
        "history" false () => ops::history(w()?.as_ref())?;
        "payment_code" false (amount_msat: Option<u64>) => ops::payment_code(w()?.as_ref(), amount_msat)?;
        "scanned" false (text: String) => Scanned::from(w()?.target(&text)?);
        "pay_quote" false (code: String, amount_msat: Option<u64>) => ops::pay_quote(w()?.as_ref(), &code, amount_msat)?;
        "pay" true (code: String, amount_msat: Option<u64>, note: Option<String>, share: Option<u32>) =>
            ops::pay(w()?.as_ref(), &code, amount_msat, note, share).await?;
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
        "pay_invoice_via" true (text: String, hub: String, provider: String, max_fee_msat: u64, lock_fee_msat: u64) => {
            let wallet = w()?;
            let providers = providers();
            let provider = http_url(&provider)?;
            if !providers.contains(&provider) {
                return Err(Failure::invalid("provider is not configured in the web wallet"));
            }
            ops::pay_invoice(wallet.as_ref(), &providers, &wallet.read_invoice(&text)?, &hub,
                &provider, Msat::from_msat(max_fee_msat), Msat::from_msat(lock_fee_msat)).await?
        };
        "ask_invoice" true (amount_msat: u64, memo: Option<String>) =>
            ops::ask_invoice(w()?.as_ref(), &providers(), Msat::from_msat(amount_msat), memo, false).await?;
        "ask_invoice_for" true (invoiced_msat: u64, memo: Option<String>) =>
            ops::ask_invoice(w()?.as_ref(), &providers(), Msat::from_msat(invoiced_msat), memo, true).await?;
        "follow_invoice" true (hash: String) => {
            let wallet = w()?;
            ops::invoice_now(wallet.as_ref(), wallet.follow_invoice(&hash).await)?
        };
        "lnurl_pay" false (text: String) => LnurlPay::from(w()?.lnurl_pay_request(&text).await?);
        "lnurl_invoice" false (pay: LnurlPay, amount_msat: u64) =>
            w()?.lnurl_invoice(&pay.into(), Msat::from_msat(amount_msat)).await?;
    }
}
