//! The wallet's bridges (the SDK's `bridges`): accounts at NWC
//! bridges, each a wallet of its own at a hub that apps pay and are paid
//! through over Nostr Wallet Connect, the phone topping them up out of its
//! notes, by hand or by rules, and connecting apps. And the notes a frozen
//! bridge exported, for the phone's recoveries to claim should its hub
//! stop cooperating ([`licash_wallet::Wallet::import_notes`]).
//!
//! Bridges count in millisatoshis, as notes do, and so does this.
//!
//! The records, what each call does over the SDK's wallet on any transport
//! and how a Lightning Address is named are for the browser's wallet to
//! share; the wallet's calls, how bridges are found and how the notes
//! imported are discarded where recoveries claim them are native.

use licash_api::bridge::{self, Budget, Connect, Direction, Permission};
use licash_wallet::{AddedBridge, BridgeRules, Transport};

#[cfg(feature = "native")]
use super::Wallet;
use crate::{LicashError, State};

/// A bridge added ([`Wallet::add_bridge`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct Bridge {
    pub url: String,
    pub name: Option<String>,
    /// The hub it pays and is paid through.
    pub hub: String,
    /// Whether anyone may keep an account there, or only its owner.
    pub open: bool,
    /// The most an account may hold, and one payment be, if bounded.
    pub max_balance_msat: Option<u64>,
    pub max_payment_msat: Option<u64>,
    /// Whether it serves Lightning Addresses ([`Wallet::bridge_address`]).
    pub addresses: bool,
    pub rules: Option<TopUpRules>,
    /// When added, in seconds since 1970.
    pub created_at: i64,
}

/// A bridge announced on Nostr that keeps an account for anyone, not added
/// yet ([`Wallet::find_bridges`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct FoundBridge {
    /// The URL it answered at, as the key that announced it: what
    /// [`Wallet::add_bridge`] takes.
    pub url: String,
    /// The name it announced itself under, else the one its info says.
    pub name: Option<String>,
    /// The hub it pays and is paid through, and whether the wallet trusts
    /// it: a top-up to one it does not is a payment through another hub.
    pub hub: String,
    pub trusted_hub: bool,
    /// The most an account may hold, and one payment be, in msat, if
    /// bounded.
    pub max_balance_msat: Option<u64>,
    pub max_payment_msat: Option<u64>,
    /// Whether it serves Lightning Addresses.
    pub addresses: bool,
}

/// When to top up a bridge account, each round: once it holds less than
/// `below_msat`, up to `up_to_msat`, at most `daily_msat` in any day, each
/// top-up's hub fee at most `max_fee_msat` if given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct TopUpRules {
    pub below_msat: u64,
    pub up_to_msat: u64,
    pub daily_msat: u64,
    pub max_fee_msat: Option<u64>,
}

/// The wallet's account at a bridge ([`Wallet::bridge_account`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BridgeAccount {
    pub balance_msat: u64,
    /// Held for payments under way.
    pub reserved_msat: u64,
    /// What a payout to the wallet of notes pays exactly now: all it can,
    /// the hub's fee on top within the balance, so that it leaves nothing.
    /// None if the bridge does not say.
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub withdrawable_msat: Option<u64>,
    /// What the account holds that is too little to pay out, and may be
    /// donated to the bridge's operator ([`Wallet::donate_dust`]): none if
    /// the bridge does not offer it, or the account does not qualify.
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub dust_msat: Option<u64>,
    pub apps: Vec<BridgeApp>,
    /// Its payments and invoices, newest first.
    pub activity: Vec<BridgeLine>,
    pub lightning_address: Option<String>,
    /// The Nostr key, as an npub, whose zaps its Lightning Address takes
    /// ([`Wallet::bridge_zap_key`]): none, it takes no zaps.
    pub zap_key: Option<String>,
}

/// An app connected to a bridge account over NWC.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BridgeApp {
    /// Its key, in hex: what revokes it.
    pub key: String,
    pub name: String,
    pub pay: bool,
    pub receive: bool,
    pub max_payment_msat: Option<u64>,
    /// What it may pay each `period`, and paid in this one.
    pub budget_msat: Option<u64>,
    pub period: Option<BudgetPeriod>,
    pub spent_msat: u64,
    pub expires_at: Option<i64>,
    pub revoked: bool,
    pub created_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum BudgetPeriod {
    Daily,
    Weekly,
    Monthly,
    Yearly,
    /// Once, for good.
    Never,
}

/// What an app connected may do ([`Wallet::connect_app`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct AppTerms {
    pub name: String,
    pub pay: bool,
    pub receive: bool,
    pub max_payment_msat: Option<u64>,
    /// None: for an app that pays, the bridge's default of 10,000 sat a
    /// week (whatever `period` says), never unlimited.
    pub budget_msat: Option<u64>,
    pub period: BudgetPeriod,
    pub expires_at: Option<i64>,
}

/// An app connected: the NWC URI to give it, shown once.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ConnectedApp {
    pub uri: String,
    pub app: BridgeApp,
}

/// A payment or invoice of a bridge account.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BridgeLine {
    pub incoming: bool,
    pub state: State,
    pub amount_msat: u64,
    pub fee_msat: u64,
    /// The key of the app that made it, if one did.
    pub app: Option<String>,
    pub description: Option<String>,
    pub created_at: i64,
    pub settled_at: Option<i64>,
    /// A donation of the whole account to the bridge's operator.
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = false))]
    pub dust_donation: bool,
}

/// A top-up made, by hand or by the rules ([`Wallet::top_up_bridges`]):
/// what the account is credited, once the bridge is told of its payment,
/// or why it was not made.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct BridgeTopUp {
    pub url: String,
    pub credits_msat: u64,
    pub error: Option<String>,
}

/// Notes a frozen bridge exported, imported ([`Wallet::import_notes`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ImportedNotes {
    /// The Nostr key of the bridge, in hex.
    pub source: String,
    pub added: u32,
    pub amount_msat: u64,
    /// Imported before.
    pub known: u32,
    /// Of a keyset the wallet never held, left out.
    pub unknown: u32,
    /// The refunds of the bridge's payments stuck, new, and what they are
    /// worth: claimed once expired on Bitcoin.
    #[cfg_attr(feature = "native", uniffi(default = 0))]
    pub locks: u32,
    #[cfg_attr(feature = "native", uniffi(default = 0))]
    pub locked_msat: u64,
}

/// A bridge's export ([`Wallet::export_bridge`]): imported, and the
/// export itself, in hex, to keep.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ExportedNotes {
    pub imported: ImportedNotes,
    pub export: String,
}

/// The notes imported of one bridge ([`Wallet::imported_notes`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ImportSource {
    pub source: String,
    pub notes: u32,
    pub amount_msat: u64,
    /// Claimed by a recovery (notes and locks), and dropped from one for
    /// good.
    pub claimed: u32,
    pub dropped: u32,
    /// The refunds of its payments stuck, and what they are worth.
    #[cfg_attr(feature = "native", uniffi(default = 0))]
    pub locks: u32,
    #[cfg_attr(feature = "native", uniffi(default = 0))]
    pub locked_msat: u64,
}

/// A name for a Lightning Address picked at random, `next` drawing the
/// numbers: two words of the BIP39 English list and two digits,
/// `amber-falcon-27`, some 400 million of them, within the bridge's rules
/// (lower case letters, digits, `-`).
pub fn address_name_by(mut next: impl FnMut() -> u32) -> String {
    let words = bip39::Language::English.word_list();
    let mut pick = |n: u32| (next() % n) as usize;
    let (first, second, digits) = (pick(2048), pick(2048), pick(100));
    format!("{}-{}-{digits:02}", words[first], words[second])
}

/// The bridges added, oldest first.
pub fn list<T: Transport>(wallet: &licash_wallet::Wallet<T>) -> Result<Vec<Bridge>, LicashError> {
    Ok(wallet.bridges()?.iter().map(shown).collect())
}

/// Add the bridge at `url`, its account registered with the pairing code
/// its operator gave if it keeps only its owner's: over plain HTTP across a
/// network only if `allow_http`. Given a Lightning Address at once, where
/// the bridge makes them and the account has none: one it already has is
/// kept. Best effort, added either way, the address named by hand later if
/// not. `random` draws the numbers its name is picked by.
pub async fn add<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    pairing: Option<String>,
    allow_http: bool,
    random: impl FnMut() -> u32,
) -> Result<Bridge, LicashError> {
    let pairing = pairing
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty());
    let (added, account) = wallet
        .add_bridge(url, pairing.as_deref(), allow_http)
        .await?;
    if added.info.lightning_address.is_some() && account.lightning_address.is_none() {
        name_address(wallet, &added.url, random).await;
    }
    Ok(shown(&added))
}

/// Keep the bridge [`licash_wallet::Wallet::adopt_bridge`] chooses of
/// `found`: the one kept already, if any, else one the wallet has an
/// account at, else the best of them. A Lightning Address is named as
/// [`add`] does, where the account is new to the owner.
pub async fn adopt<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    found: &[FoundBridge],
    random: impl FnMut() -> u32,
) -> Result<Bridge, LicashError> {
    let candidates: Vec<_> = found
        .iter()
        .map(|b| licash_wallet::BridgeCandidate {
            url: b.url.clone(),
            at_trusted_hub: b.trusted_hub,
        })
        .collect();
    let (added, account) = wallet.adopt_bridge(&candidates).await?;
    if let Some(account) = account {
        if added.info.lightning_address.is_some() && account.lightning_address.is_none() {
            name_address(wallet, &added.url, random).await;
        }
    }
    Ok(shown(&added))
}

/// Name the account at the bridge at `url` at random, another name tried
/// should one be taken; nothing if none is given.
pub async fn name_address<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    mut random: impl FnMut() -> u32,
) {
    for _ in 0..3 {
        let name = address_name_by(&mut random);
        match wallet.bridge_username(url, Some(&name)).await {
            Ok(_) => return,
            Err(e) if e.to_string().contains("is taken") => continue,
            Err(e) => {
                tracing::warn!("a Lightning Address not given at {url}: {e}");
                return;
            }
        }
    }
    tracing::warn!("a Lightning Address not given at {url}: every name tried taken");
}

/// A bridge found announced as `announced`, whose info says the rest, at
/// `url`: what [`Wallet::find_bridges`] answers.
pub fn found(
    announced: Option<String>,
    info: bridge::Info,
    url: String,
    at_trusted_hub: bool,
) -> FoundBridge {
    FoundBridge {
        name: announced.or(info.name),
        hub: info.hub,
        trusted_hub: at_trusted_hub,
        max_balance_msat: info.max_balance,
        max_payment_msat: info.max_payment,
        addresses: info.lightning_address.is_some(),
        url,
    }
}

/// Top the bridge at `url` up by `rules` each round, or no more.
pub fn set_rules<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    rules: Option<TopUpRules>,
) -> Result<(), LicashError> {
    let rules = rules.map(|r| BridgeRules {
        below: crate::msat(r.below_msat),
        up_to: crate::msat(r.up_to_msat),
        daily: crate::msat(r.daily_msat),
        max_fee: r.max_fee_msat.map(crate::msat),
    });
    Ok(wallet.set_bridge_rules(url, rules)?)
}

/// The wallet's account at the bridge at `url`, as it says.
pub async fn account<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
) -> Result<BridgeAccount, LicashError> {
    Ok(account_of(wallet.bridge_account(url).await?))
}

/// Connect an app to the account at the bridge at `url`, on `terms`.
pub async fn connect<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    terms: AppTerms,
) -> Result<ConnectedApp, LicashError> {
    let name = terms.name.trim().to_owned();
    if name.is_empty() {
        return Err(LicashError::invalid("an app is named"));
    }
    let permissions = (terms.pay.then_some(Permission::Pay).into_iter())
        .chain(terms.receive.then_some(Permission::Receive))
        .collect::<Vec<_>>();
    if permissions.is_empty() {
        return Err(LicashError::invalid("an app may pay, be paid, or both"));
    }
    let connect = Connect {
        name,
        permissions,
        max_payment: terms.max_payment_msat,
        budget: terms.budget_msat.map(|amount| Budget {
            amount,
            period: period_of(terms.period),
        }),
        expires_at: terms.expires_at,
    };
    let connected = wallet.bridge_connect(url, &connect).await?;
    Ok(ConnectedApp {
        uri: connected.uri,
        app: app_of(connected.connection),
    })
}

/// Revoke the app of key `key` at the bridge at `url`, for good.
pub async fn revoke<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    key: &str,
) -> Result<BridgeApp, LicashError> {
    Ok(app_of(wallet.bridge_revoke(url, key).await?))
}

/// Name the account's Lightning Address at the bridge at `url`, or none:
/// the account as it then is.
pub async fn address<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    name: Option<String>,
) -> Result<BridgeAccount, LicashError> {
    let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
    Ok(account_of(
        wallet.bridge_username(url, name.as_deref()).await?,
    ))
}

/// Set the Nostr key, `key` an npub or in hex, whose zaps the account's
/// Lightning Address at the bridge at `url` takes, or none: the account as
/// it then is. A blank key is refused, not taken for none.
pub async fn zap_key<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    key: Option<String>,
) -> Result<BridgeAccount, LicashError> {
    Ok(account_of(
        wallet.bridge_zap_key(url, key.as_deref()).await?,
    ))
}

/// Top the account at the bridge at `url` up by `amount_msat`, in notes at
/// its hub, the hub's fee at most `max_fee_msat` on top if given: credited
/// whole.
pub async fn top_up<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    amount_msat: u64,
    max_fee_msat: Option<u64>,
) -> Result<BridgeTopUp, LicashError> {
    let (amount, max_fee) = (crate::msat(amount_msat), max_fee_msat.map(crate::msat));
    Ok(top_up_of(wallet.top_up_bridge(url, amount, max_fee).await?))
}

/// Have the bridge at `url` pay `amount_msat` of the account back to the
/// wallet in notes at its hub, the hub's fee on top out of the account:
/// where its payment stands.
pub async fn withdraw<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
    amount_msat: u64,
) -> Result<State, LicashError> {
    let paid = wallet
        .withdraw_bridge(url, crate::msat(amount_msat))
        .await?;
    Ok(state_of(paid.state))
}

/// Top up each bridge whose rules say so, in notes at its hub: none if no
/// bridge has rules. First, as each round does, the donations to bridges
/// the owner approved and whose answer did not come are asked again, best
/// effort: no new one is ever made.
pub async fn top_up_all<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<BridgeTopUp>, LicashError> {
    let _background = licash_wallet::Background::enter();
    if let Err(e) = wallet.settle_bridge_dust(None).await {
        tracing::info!("donations to bridges not settled: {e}");
    }
    if !wallet.bridges()?.iter().any(|b| b.rules.is_some()) {
        return Ok(Vec::new());
    }
    let done = wallet.top_up_bridges().await?;
    Ok(done
        .into_iter()
        .map(|(url, topped)| match topped {
            Ok(topped) => top_up_of(topped),
            Err(e) => BridgeTopUp {
                url,
                credits_msat: 0,
                error: Some(e.to_string()),
            },
        })
        .collect())
}

/// Freeze the bridge at `url` for good and import its notes, for the
/// wallet's recoveries to claim should its hub stop cooperating. It pays
/// nothing out from then on, until its operator unfreezes it.
pub async fn export<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    url: &str,
) -> Result<ExportedNotes, LicashError> {
    let (imported, export) = wallet.export_bridge(url).await?;
    Ok(ExportedNotes {
        imported: imported_of(imported),
        export: hex::encode(export),
    })
}

/// Import the notes of a frozen bridge, its export in hex, as its operator
/// gave it.
pub fn import<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    export: &str,
) -> Result<ImportedNotes, LicashError> {
    let export =
        hex::decode(export.trim()).map_err(|_| LicashError::invalid("not an export of notes"))?;
    Ok(imported_of(wallet.import_notes(&export)?))
}

/// The notes imported, by bridge.
pub fn imported<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
) -> Result<Vec<ImportSource>, LicashError> {
    let sources = wallet.imported_notes()?;
    Ok(sources
        .into_iter()
        .map(|s| ImportSource {
            source: s.source,
            notes: count(s.notes),
            amount_msat: s.amount.msat(),
            claimed: count(s.claimed),
            dropped: count(s.void),
            locks: count(s.locks),
            locked_msat: s.locked.msat(),
        })
        .collect())
}

pub fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub fn shown(added: &AddedBridge) -> Bridge {
    let info = &added.info;
    Bridge {
        url: added.url.clone(),
        name: info.name.clone(),
        hub: info.hub.clone(),
        open: info.open,
        max_balance_msat: info.max_balance,
        max_payment_msat: info.max_payment,
        addresses: info.lightning_address.is_some(),
        rules: added.rules.map(|r| TopUpRules {
            below_msat: r.below.msat(),
            up_to_msat: r.up_to.msat(),
            daily_msat: r.daily.msat(),
            max_fee_msat: r.max_fee.map(|m| m.msat()),
        }),
        created_at: added.created_at,
    }
}

pub fn account_of(account: bridge::Account) -> BridgeAccount {
    BridgeAccount {
        balance_msat: account.balance,
        reserved_msat: account.reserved,
        withdrawable_msat: account.withdrawable,
        dust_msat: account.dust,
        apps: account.connections.into_iter().map(app_of).collect(),
        activity: (account.activity.into_iter())
            .map(|a| BridgeLine {
                incoming: a.direction == Direction::Incoming,
                state: state_of(a.state),
                amount_msat: a.amount,
                fee_msat: a.fee,
                app: a.connection,
                description: a.description,
                created_at: a.created_at,
                settled_at: a.settled_at,
                dust_donation: a.dust_donation,
            })
            .collect(),
        lightning_address: account.lightning_address,
        zap_key: account
            .zap_key
            .map(|k| licash_wallet::npub(&k).unwrap_or(k)),
    }
}

pub fn app_of(c: bridge::Connection) -> BridgeApp {
    BridgeApp {
        pay: c.permissions.contains(&Permission::Pay),
        receive: c.permissions.contains(&Permission::Receive),
        max_payment_msat: c.max_payment,
        budget_msat: c.budget.as_ref().map(|b| b.amount),
        period: c.budget.as_ref().map(|b| match b.period {
            bridge::Period::Daily => BudgetPeriod::Daily,
            bridge::Period::Weekly => BudgetPeriod::Weekly,
            bridge::Period::Monthly => BudgetPeriod::Monthly,
            bridge::Period::Yearly => BudgetPeriod::Yearly,
            bridge::Period::Never => BudgetPeriod::Never,
        }),
        spent_msat: c.spent,
        key: c.key,
        name: c.name,
        expires_at: c.expires_at,
        revoked: c.revoked,
        created_at: c.created_at,
    }
}

pub fn period_of(period: BudgetPeriod) -> bridge::Period {
    match period {
        BudgetPeriod::Daily => bridge::Period::Daily,
        BudgetPeriod::Weekly => bridge::Period::Weekly,
        BudgetPeriod::Monthly => bridge::Period::Monthly,
        BudgetPeriod::Yearly => bridge::Period::Yearly,
        BudgetPeriod::Never => bridge::Period::Never,
    }
}

pub fn state_of(state: bridge::State) -> State {
    match state {
        bridge::State::Settled => State::Done,
        bridge::State::Pending => State::Pending,
        bridge::State::Failed | bridge::State::Expired => State::Failed,
    }
}

pub fn imported_of(imported: licash_wallet::Imported) -> ImportedNotes {
    ImportedNotes {
        source: imported.source,
        added: count(imported.added),
        amount_msat: imported.amount.msat(),
        known: count(imported.known),
        unknown: count(imported.unknown),
        locks: count(imported.locks),
        locked_msat: imported.locked.msat(),
    }
}

pub fn top_up_of(topped: licash_wallet::BridgeTopUp) -> BridgeTopUp {
    BridgeTopUp {
        url: topped.url,
        credits_msat: topped.amount.msat(),
        error: None,
    }
}

/// A name for a Lightning Address picked at random ([`address_name_by`]).
#[cfg(all(test, feature = "native"))]
fn address_name() -> String {
    use rand_core::{OsRng, RngCore};
    address_name_by(|| OsRng.next_u32())
}

#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// The bridges added, oldest first.
    pub fn bridges(&self) -> Result<Vec<Bridge>, LicashError> {
        list(&self.wallet)
    }

    /// Add the bridge at `url`, its account registered with the pairing
    /// code its operator gave if it keeps only its owner's: over plain HTTP
    /// across a network only if `allow_http`.
    pub fn add_bridge(
        &self,
        url: String,
        pairing: Option<String>,
        allow_http: bool,
    ) -> Result<Bridge, LicashError> {
        let _timed = crate::log::timed("add_bridge");
        let random = || {
            use rand_core::{OsRng, RngCore};
            OsRng.next_u32()
        };
        self.operation(add(&self.wallet, &url, pairing, allow_http, random))
    }

    /// Keep a bridge, chosen by the wallet and kept, never moved: the one it
    /// keeps already, else one it has an account at ([`Wallet::find_bridges`]
    /// on `relays` and the hubs' lists, as after a restore), else the best
    /// found, at a trusted hub, of the lowest fee. Refused if none qualifies:
    /// [`Wallet::add_bridge`] adds one by its URL, as a private bridge.
    pub fn adopt_bridge(&self, relays: Vec<String>) -> Result<Bridge, LicashError> {
        let _timed = crate::log::timed("adopt_bridge");
        let kept = self.wallet.bridges()?;
        // Asked nothing of the network where one is kept.
        let found = match kept.is_empty() {
            true => self.discover_bridges(relays)?,
            false => Vec::new(),
        };
        let random = || {
            use rand_core::{OsRng, RngCore};
            OsRng.next_u32()
        };
        self.operation(adopt(&self.wallet, &found, random))
    }

    /// Name the account at the bridge at `url` at random, another name
    /// tried should one be taken; nothing if none is given.
    fn name_address(&self, url: &str) {
        let random = || {
            use rand_core::{OsRng, RngCore};
            OsRng.next_u32()
        };
        self.operation(name_address(&self.wallet, url, random));
    }

    /// The bridges announced on Nostr, on `relays` as well as on those the
    /// hubs trusted name, such as [`crate::default_relays`], that keep an
    /// account for anyone and are not added yet: each at a URL that
    /// answered as the key announcing it, those at hubs trusted first.
    /// Those reached only over plain HTTP across a network are left out.
    /// Adding one is [`Wallet::add_bridge`], the owner's call.
    pub fn find_bridges(&self, relays: Vec<String>) -> Result<Vec<FoundBridge>, LicashError> {
        let _timed = crate::log::timed("find_bridges");
        self.discover_bridges(relays)
    }

    fn discover_bridges(&self, relays: Vec<String>) -> Result<Vec<FoundBridge>, LicashError> {
        let mut asked = licash_nostr::wallet::hub_relays(&self.wallet)?;
        for relay in relays {
            let relay = relay.trim().to_owned();
            if !relay.is_empty() && !asked.contains(&relay) {
                asked.push(relay);
            }
        }
        if asked.is_empty() {
            return Err(LicashError::invalid("no relays to find bridges on"));
        }
        let found = licash_nostr::wallet::bridges_found(&self.wallet, &asked, &self.route);
        let found = self
            .runtime
            .block_on(found)
            .map_err(|e| LicashError::from_any(e, |reason| LicashError::Unavailable { reason }))?;
        Ok(found
            .into_iter()
            .map(|b| self::found(b.name, b.info, b.url, b.at_trusted_hub))
            .collect())
    }

    /// Forget the bridge at `url`: its account stays there.
    pub fn remove_bridge(&self, url: String) -> Result<(), LicashError> {
        Ok(self.wallet.remove_bridge(&url)?)
    }

    /// Top the bridge at `url` up by `rules` each round, or no more.
    pub fn set_bridge_rules(
        &self,
        url: String,
        rules: Option<TopUpRules>,
    ) -> Result<(), LicashError> {
        set_rules(&self.wallet, &url, rules)
    }

    /// The wallet's account at the bridge at `url`, as it says.
    pub fn bridge_account(&self, url: String) -> Result<BridgeAccount, LicashError> {
        self.operation(account(&self.wallet, &url))
    }

    /// Connect an app to the account at the bridge at `url`, on `terms`.
    pub fn connect_app(&self, url: String, terms: AppTerms) -> Result<ConnectedApp, LicashError> {
        let _timed = crate::log::timed("connect_app");
        self.operation(connect(&self.wallet, &url, terms))
    }

    /// Revoke the app of key `key` at the bridge at `url`, for good.
    pub fn revoke_app(&self, url: String, key: String) -> Result<BridgeApp, LicashError> {
        self.operation(revoke(&self.wallet, &url, &key))
    }

    /// Name the account's Lightning Address at the bridge at `url`, or
    /// none: the account as it then is.
    pub fn bridge_address(
        &self,
        url: String,
        name: Option<String>,
    ) -> Result<BridgeAccount, LicashError> {
        self.operation(address(&self.wallet, &url, name))
    }

    /// Set the Nostr key, `key` an npub or in hex, whose zaps the account's
    /// Lightning Address at the bridge at `url` takes, or none: the account
    /// as it then is.
    pub fn bridge_zap_key(
        &self,
        url: String,
        key: Option<String>,
    ) -> Result<BridgeAccount, LicashError> {
        self.operation(zap_key(&self.wallet, &url, key))
    }

    /// Top the account at the bridge at `url` up by `amount_msat`, in notes
    /// at its hub, the hub's fee at most `max_fee_msat` on top if given:
    /// credited whole.
    pub fn top_up_bridge(
        &self,
        url: String,
        amount_msat: u64,
        max_fee_msat: Option<u64>,
    ) -> Result<BridgeTopUp, LicashError> {
        let _timed = crate::log::timed("top_up_bridge");
        self.operation(top_up(&self.wallet, &url, amount_msat, max_fee_msat))
    }

    /// Have the bridge at `url` pay `amount_msat` of the account back to
    /// the wallet in notes at its hub, the hub's fee on top out of the
    /// account: where its payment stands.
    pub fn withdraw_bridge(&self, url: String, amount_msat: u64) -> Result<State, LicashError> {
        let _timed = crate::log::timed("withdraw_bridge");
        self.operation(withdraw(&self.wallet, &url, amount_msat))
    }

    /// Top up each bridge whose rules say so, in notes at its hub.
    pub fn top_up_bridges(&self) -> Result<Vec<BridgeTopUp>, LicashError> {
        let _timed = crate::log::timed("top_up_bridges");
        self.runtime.block_on(top_up_all(&self.wallet))
    }

    /// Freeze the bridge at `url` for good and import its notes, for the
    /// wallet's recoveries to claim should its hub stop cooperating. It
    /// pays nothing out from then on, until its operator unfreezes it.
    pub fn export_bridge(&self, url: String) -> Result<ExportedNotes, LicashError> {
        let _timed = crate::log::timed("export_bridge");
        self.operation(export(&self.wallet, &url))
    }

    /// Import the notes of a frozen bridge, its export in hex, as its
    /// operator gave it.
    pub fn import_notes(&self, export: String) -> Result<ImportedNotes, LicashError> {
        import(&self.wallet, &export)
    }

    /// The notes imported, by bridge.
    pub fn imported_notes(&self) -> Result<Vec<ImportSource>, LicashError> {
        imported(&self.wallet)
    }

    /// Forget the notes imported of the bridge of key `source` that no
    /// recovery claims, for it to be unfrozen: refused while one not yet
    /// over claims some.
    pub fn discard_imported(&self, source: String) -> Result<u32, LicashError> {
        let gone = licash_contracts::holder::recovery::discard_import(&self.wallet, &source)
            .map_err(|e| LicashError::from_any(e, |reason| LicashError::Failed { reason }))?;
        Ok(count(gone))
    }
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::address_name;

    #[test]
    fn a_lightning_address_is_named_two_words_and_two_digits() {
        let words = bip39::Language::English.word_list();
        for _ in 0..100 {
            let name = address_name();
            let parts: Vec<&str> = name.split('-').collect();
            assert_eq!(parts.len(), 3, "{name}");
            assert!(
                words.contains(&parts[0]) && words.contains(&parts[1]),
                "{name}"
            );
            assert!(
                parts[2].len() == 2 && parts[2].bytes().all(|b| b.is_ascii_digit()),
                "{name}"
            );
            assert!(name.len() <= 64, "{name}");
        }
        // At random: not the same twice in a row, but for a chance of one in
        // some 400 million.
        assert_ne!(address_name(), address_name());
    }
}
