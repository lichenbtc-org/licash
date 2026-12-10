//! Records shared with the desktop view's JSON protocol.

use std::collections::HashSet;

use licash::spend::ChainProfile;
use licash_wallet::{Msat, PaymentCode};

pub use licash_mobile::{
    Activity, Balance, Details, Kind, LicashError, NotesOf, PayoutQuote, PayoutRange, Scanned,
    State,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Network {
    Signet,
    Mutinynet,
    Regtest,
}

impl Network {
    pub fn profile(self) -> ChainProfile {
        match self {
            Self::Signet => ChainProfile::Core30Signet,
            Self::Mutinynet => ChainProfile::Mutinynet,
            Self::Regtest => ChainProfile::Core30DefaultRegtest,
        }
    }

    pub fn of(profile: ChainProfile) -> Result<Self, Failure> {
        match profile {
            ChainProfile::Core30Mainnet => {
                Err(Failure::invalid("mainnet is not in the web wallet"))
            }
            ChainProfile::Core30Signet => Ok(Self::Signet),
            ChainProfile::Mutinynet => Ok(Self::Mutinynet),
            ChainProfile::Core30DefaultRegtest => Ok(Self::Regtest),
        }
    }

    pub fn name(self) -> &'static str {
        self.profile().name()
    }
}

#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Failure {
    #[error("{reason}")]
    Invalid { reason: String },
    #[error("{reason}")]
    Unavailable { reason: String },
    #[error("{reason}")]
    Pending { reason: String },
    #[error("{} needed, {} available", Msat::from_msat(*needed_msat), Msat::from_msat(*available_msat))]
    Insufficient {
        needed_msat: u64,
        available_msat: u64,
    },
    #[error("a payment at hub {url}, not trusted yet")]
    UnknownHub { url: String },
    #[error("hub {hub} charges more than agreed: approve its fees to pay there")]
    FeesRaised { hub: String },
    #[error("{reason}")]
    FeeRose {
        who: String,
        agreed_msat: u64,
        asked_msat: u64,
        reason: String,
    },
    #[error("{reason}")]
    Failed { reason: String },
    /// A vault not opened: the browser has not promised to keep the data it
    /// is watched from, and the call did not say it may go on (the view asks
    /// the person, and calls again with `storage_risk_accepted: true`).
    #[cfg(feature = "vaults")]
    #[error("{reason}")]
    StorageNotKept { reason: String },
    #[error("hub {hub} keeps no note with a payment")]
    NoteUnkept { hub: String },
    #[error("someone already took this bearer note")]
    BearerClaimed,
}

impl Failure {
    pub fn invalid(reason: impl ToString) -> Self {
        Self::Invalid {
            reason: reason.to_string(),
        }
    }

    pub fn unavailable(reason: impl ToString) -> Self {
        Self::Unavailable {
            reason: reason.to_string(),
        }
    }

    #[cfg(feature = "vaults")]
    pub fn storage_not_kept(reason: impl ToString) -> Self {
        Self::StorageNotKept {
            reason: reason.to_string(),
        }
    }

    pub fn failed(reason: impl ToString) -> Self {
        Self::Failed {
            reason: reason.to_string(),
        }
    }

    pub fn json(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or_else(|_| json!({"kind": "failed"}));
        value["message"] = self.to_string().into();
        value
    }
}

impl From<LicashError> for Failure {
    fn from(error: LicashError) -> Self {
        let reason = error.to_string();
        match error {
            LicashError::Invalid { .. } => Self::Invalid { reason },
            LicashError::Unavailable { .. } => Self::Unavailable { reason },
            LicashError::Pending { .. } => Self::Pending { reason },
            LicashError::Insufficient {
                needed_msat,
                available_msat,
            } => Self::Insufficient {
                needed_msat,
                available_msat,
            },
            LicashError::UnknownHub { url } => Self::UnknownHub { url },
            LicashError::FeesRaised { hub } => Self::FeesRaised { hub },
            LicashError::FeeRose {
                who,
                agreed_msat,
                asked_msat,
                reason,
            } => Self::FeeRose {
                who,
                agreed_msat,
                asked_msat,
                reason,
            },
            LicashError::NoteUnkept { hub } => Self::NoteUnkept { hub },
            LicashError::BearerClaimed => Self::BearerClaimed,
            LicashError::Failed { .. } => Self::Failed { reason },
            // The web wallet has no Tor: nothing it does is meant to need it.
            LicashError::NeedsTor => Self::Invalid { reason },
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        Self::failed(error)
    }
}

impl From<licash_wallet::Error> for Failure {
    fn from(error: licash_wallet::Error) -> Self {
        use licash_wallet::Error as E;
        let reason = error.to_string();
        match error {
            E::Unavailable { .. } => Self::Unavailable { reason },
            E::Pending { .. } | E::NoteTaken => Self::Pending { reason },
            E::Insufficient { needed, available } => Self::Insufficient {
                needed_msat: needed.msat(),
                available_msat: available.msat(),
            },
            E::UnknownHub(url) => Self::UnknownHub { url },
            E::FeesRaised { hub } => Self::FeesRaised { hub },
            E::NoteUnkept { hub } => Self::NoteUnkept { hub },
            E::BearerClaimed => Self::BearerClaimed,
            E::FeeRose {
                who, agreed, asked, ..
            } => Self::FeeRose {
                who,
                agreed_msat: agreed.msat(),
                asked_msat: asked.msat(),
                reason,
            },
            E::Setup(_) | E::Storage(_) => Self::Failed { reason },
            _ => Self::Invalid { reason },
        }
    }
}

/// The last look in blocks for payments, as the desktop host tells it
/// (`Scan` in `types.ts`).
#[derive(Clone, Serialize)]
pub struct Scan {
    pub from: u32,
    pub next: u32,
    pub height: u32,
    pub tweaks: bool,
    pub found: u32,
    pub found_value: u64,
}

#[derive(Serialize)]
pub struct Hub {
    url: String,
    fee_base_msat: u64,
    fee_ppm: u64,
    fee_output_msat: u64,
    deposits: Option<Range>,
    silent: bool,
    mailbox: bool,
    lock_fee: Rate,
    refund_fee: Rate,
    deposit_fee: Option<Rate>,
    contracts: Option<Value>,
}

#[derive(Serialize)]
struct Range {
    min: u64,
    max: u64,
}

#[derive(Serialize)]
struct Rate {
    base_msat: u64,
    ppm: u64,
}

impl From<licash_api::Fee> for Rate {
    fn from(fee: licash_api::Fee) -> Self {
        Self {
            base_msat: fee.base.msat(),
            ppm: fee.ppm,
        }
    }
}

impl Hub {
    pub fn of(url: String, info: &licash_api::Info, network: ChainProfile) -> Self {
        Self {
            url,
            fee_base_msat: info.fees.spend.base.msat(),
            fee_ppm: info.fees.spend.ppm,
            fee_output_msat: info.fees.output_msat.msat(),
            deposits: info.deposits.as_ref().map(|d| Range { min: d.min, max: d.max }),
            silent: info.tweaks.is_some(),
            mailbox: !info.mailbox_relays(network).is_empty(),
            lock_fee: info.fees.lock.into(),
            refund_fee: info.fees.refund.into(),
            deposit_fee: info.deposits.as_ref().map(|d| d.fee.into()),
            contracts: info.contracts.map(|c| {
                let r = c.range;
                json!({
                    "cap": r.min_cap,
                    "price": r.price(r.min_cap, r.min_blocks, r.min_cap),
                    "blocks": r.min_blocks, "mock": c.mock,
                    "range": {
                        "min_cap": r.min_cap, "max_cap": r.max_cap, "min_blocks": r.min_blocks,
                        "max_blocks": r.max_blocks, "per_coin": r.per_coin, "reserve": r.reserve,
                        "fee": r.fee, "ppm_year": r.ppm_year, "ppm_year_funded": r.ppm_year_funded,
                        "year_blocks": r.year_blocks,
                    },
                    "funds": c.funds, "full": c.full, "exit_blocks": c.windows.map(|w| w.exit_blocks()),
                })
            }),
        }
    }
}

#[derive(Serialize)]
pub struct FoundHub {
    pub name: Option<String>,
    pub hub: Hub,
}

#[derive(Debug, Default, Serialize)]
pub struct Code {
    pub text: String,
    pub qr: String,
    pub address: Option<String>,
    pub silent: Option<String>,
}

impl From<PaymentCode> for Code {
    fn from(code: PaymentCode) -> Self {
        Self {
            text: code.to_string(),
            qr: code.qr(),
            address: code.address.map(|a| a.assume_checked().to_string()),
            silent: code.silent.map(|a| a.to_string()),
        }
    }
}

/// What `target` is, as the desktop host tells it: the Android core's
/// (`licash_mobile::Scanned`), bearer notes included, which the wallet
/// previews.
pub fn scanned<T: licash_wallet::Transport>(
    wallet: &licash_wallet::Wallet<T>,
    target: licash_wallet::Target,
) -> Result<Scanned, Failure> {
    use licash_wallet::Target;
    Ok(match target {
        Target::Code { code, notes } => Scanned::Code {
            amount_msat: code.amount.map(Msat::msat),
            notes,
        },
        Target::Visit { code } => Scanned::Visit {
            amount_msat: code.amount.map(Msat::msat),
        },
        Target::Bitcoin { address, amount } => Scanned::Bitcoin { address, amount },
        Target::Payment => Scanned::Payment,
        Target::Invoice(i) => Scanned::Invoice {
            amount_msat: i.amount.msat(),
            description: i.description,
        },
        Target::Lnurl { payee } => Scanned::Lnurl { payee },
        Target::Bearer(note) => licash_mobile::bearers::scanned(wallet, &note)?,
    })
}

#[derive(Default, Serialize)]
pub struct PayQuote {
    pub hub: String,
    pub amount_msat: u64,
    pub fee_msat: u64,
    pub swap_from: Option<String>,
    pub swapped_msat: u64,
    pub swap_fee_msat: u64,
    pub trusted: bool,
}

#[derive(Default, Serialize)]
pub struct Paid {
    pub id: String,
    pub amount_msat: u64,
    pub hub: String,
    pub kept: bool,
    pub delivered: bool,
    pub handover: Option<String>,
    pub undelivered: Option<String>,
}

#[derive(Default, Serialize)]
pub struct InvoiceQuote {
    pub hub: String,
    pub amount_msat: u64,
    pub fee_msat: u64,
    pub description: Option<String>,
    pub provider: ViaProvider,
}

#[derive(Default, Serialize)]
pub struct ViaProvider {
    pub url: String,
    pub name: Option<String>,
    pub fee_msat: u64,
    pub lock_fee_msat: u64,
    pub refund_blocks: u32,
}

#[derive(Default, Deserialize, Serialize)]
pub struct LnurlPay {
    pub payee: String,
    pub min_msat: u64,
    pub max_msat: u64,
    pub description: Option<String>,
    pub callback: String,
    pub metadata: String,
}

impl From<licash_wallet::LnurlPayRequest> for LnurlPay {
    fn from(pay: licash_wallet::LnurlPayRequest) -> Self {
        Self {
            min_msat: pay.min_msat,
            max_msat: pay.max_msat,
            payee: pay.payee,
            description: pay.description,
            callback: pay.callback,
            metadata: pay.metadata,
        }
    }
}

impl From<LnurlPay> for licash_wallet::LnurlPayRequest {
    fn from(pay: LnurlPay) -> Self {
        Self {
            min_msat: pay.min_msat,
            max_msat: pay.max_msat,
            payee: pay.payee,
            description: pay.description,
            callback: pay.callback,
            metadata: pay.metadata,
        }
    }
}

pub fn hub_url(input: &str) -> Result<String, Failure> {
    let input = input.trim();
    if input.contains("://") {
        return http_url(input);
    }
    let host = input.split(['/', ':']).next().unwrap_or_default();
    let scheme = if host.to_ascii_lowercase().ends_with(".onion") {
        "http"
    } else {
        "https"
    };
    http_url(&format!("{scheme}://{input}"))
}

pub fn http_url(input: &str) -> Result<String, Failure> {
    let input = input.trim();
    let url = Url::parse(input).map_err(|_| Failure::invalid("expected an HTTP(S) URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || !input.contains("://")
    {
        return Err(Failure::invalid(
            "expected an HTTP(S) URL without credentials, query, or fragment",
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// `first` then `then`, each URL once, in order.
pub fn merge_providers(first: &[String], then: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    first
        .iter()
        .chain(then)
        .filter(|url| seen.insert(url.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(value: impl Serialize, expected: &[&str]) {
        let value = serde_json::to_value(value).unwrap();
        let actual: HashSet<_> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(actual, expected.iter().copied().collect());
    }

    #[test]
    fn view_keys_match_the_ui() {
        keys(
            Balance::default(),
            &[
                "notes_msat",
                "notes_pending_msat",
                "onchain",
                "moving",
                "kept",
                "opening",
                "covered_msat",
                "reserved",
                "opening_coins",
                "fees",
            ],
        );
        let rate = || Rate {
            base_msat: 0,
            ppm: 0,
        };
        let hub = Hub {
            url: "hub".into(),
            fee_base_msat: 0,
            fee_ppm: 0,
            fee_output_msat: 0,
            deposits: None,
            silent: false,
            mailbox: false,
            lock_fee: rate(),
            refund_fee: rate(),
            deposit_fee: None,
            contracts: None,
        };
        keys(
            hub,
            &[
                "url",
                "fee_base_msat",
                "fee_ppm",
                "fee_output_msat",
                "deposits",
                "silent",
                "mailbox",
                "lock_fee",
                "refund_fee",
                "deposit_fee",
                "contracts",
            ],
        );
        keys(Code::default(), &["text", "qr", "address", "silent"]);
        keys(
            PayQuote::default(),
            &[
                "hub",
                "amount_msat",
                "fee_msat",
                "swap_from",
                "swapped_msat",
                "swap_fee_msat",
                "trusted",
            ],
        );
        keys(
            Paid::default(),
            &[
                "id",
                "amount_msat",
                "hub",
                "kept",
                "delivered",
                "handover",
                "undelivered",
            ],
        );
        keys(
            InvoiceQuote::default(),
            &["hub", "amount_msat", "fee_msat", "description", "provider"],
        );
        keys(
            ViaProvider::default(),
            &["url", "name", "fee_msat", "lock_fee_msat", "refund_blocks"],
        );
        keys(
            LnurlPay::default(),
            &[
                "payee",
                "min_msat",
                "max_msat",
                "description",
                "callback",
                "metadata",
            ],
        );
    }

    #[test]
    fn scanned_variants_match_the_ui() {
        let variants: [(Scanned, &str, &[&str]); 7] = [
            (
                Scanned::Code {
                    amount_msat: None,
                    notes: true,
                },
                "code",
                &["type", "amount_msat", "notes"],
            ),
            (
                Scanned::Visit { amount_msat: None },
                "visit",
                &["type", "amount_msat"],
            ),
            (
                Scanned::Bitcoin {
                    address: "addr".into(),
                    amount: None,
                },
                "bitcoin",
                &["type", "address", "amount"],
            ),
            (Scanned::Payment, "payment", &["type"]),
            (
                Scanned::Invoice {
                    amount_msat: 80,
                    description: None,
                },
                "invoice",
                &["type", "amount_msat", "description"],
            ),
            (
                Scanned::Lnurl {
                    payee: "payee".into(),
                },
                "lnurl",
                &["type", "payee"],
            ),
            (
                Scanned::Bearer {
                    id: "id".into(),
                    amount_msat: 80,
                    hub: "https://hub.test".into(),
                    trusted: true,
                    fee_msat: None,
                    made_here: false,
                    state: None,
                    text: "licashbearer1...".into(),
                },
                "bearer",
                &[
                    "type",
                    "id",
                    "amount_msat",
                    "hub",
                    "trusted",
                    "fee_msat",
                    "made_here",
                    "state",
                    "text",
                ],
            ),
        ];
        for (scanned, variant, expected) in variants {
            let value = serde_json::to_value(scanned).unwrap();
            assert_eq!(value["type"], variant);
            keys(value, expected);
        }
    }

    #[test]
    fn bearer_records_match_the_desktop_shape() {
        use licash_mobile::{BearerItem, BearerStatus, ScanRead};
        let item = BearerItem {
            id: "id".into(),
            made: true,
            hub: "https://hub.test".into(),
            amount_msat: 80,
            state: BearerStatus::TakenBack,
            text: None,
            created_at: 1,
            checked_at: None,
            settled_at: None,
            reason: None,
        };
        let value = serde_json::to_value(item).unwrap();
        keys(
            value.clone(),
            &[
                "id",
                "made",
                "hub",
                "amount_msat",
                "state",
                "text",
                "created_at",
                "checked_at",
                "settled_at",
                "reason",
            ],
        );
        assert_eq!(value["state"], "taken_back");
        let reads = [
            (ScanRead::NotAFrame, json!({"type": "not_a_frame"})),
            (
                ScanRead::Progress { percent: 40 },
                json!({"type": "progress", "percent": 40}),
            ),
            (
                ScanRead::Complete { text: "t".into() },
                json!({"type": "complete", "text": "t"}),
            ),
            (
                ScanRead::Invalid { reason: "r".into() },
                json!({"type": "invalid", "reason": "r"}),
            ),
        ];
        for (read, shape) in reads {
            assert_eq!(serde_json::to_value(read).unwrap(), shape);
        }
        let claimed = json!({"kind": "bearer_claimed",
            "message": "someone already took this bearer note"});
        assert_eq!(
            Failure::from(licash_wallet::Error::BearerClaimed).json(),
            claimed
        );
        assert_eq!(Failure::from(LicashError::BearerClaimed).json(), claimed);
    }

    #[test]
    fn failures_match_the_desktop_shape() {
        use licash_wallet::Error;
        let needed = Msat::from_msat(4000);
        let available = Msat::from_msat(3000);
        assert_eq!(
            Failure::from(Error::Insufficient { needed, available }).json(),
            json!({"kind": "insufficient", "needed_msat": 4000, "available_msat": 3000,
                "message": format!("{needed} needed, {available} available")}),
        );
        assert_eq!(
            Failure::from(Error::UnknownHub("hub".into())).json(),
            json!({"kind": "unknown_hub", "url": "hub", "message": "a payment at hub hub, not trusted yet"}),
        );
        assert_eq!(
            Failure::from(Error::FeeRose {
                who: "hub".into(),
                agreed: available,
                asked: needed,
                reason: "fee changed".into()
            })
            .json(),
            json!({"kind": "fee_rose", "who": "hub", "agreed_msat": 3000, "asked_msat": 4000,
                "reason": "fee changed", "message": "fee changed"}),
        );
    }

    #[test]
    fn normalizes_urls_and_merges_providers_in_order() {
        assert_eq!(hub_url(" hub.test:9000 ").unwrap(), "https://hub.test:9000");
        assert_eq!(hub_url("abc.onion/hub/").unwrap(), "http://abc.onion/hub");
        assert_eq!(hub_url("http://abc.onion").unwrap(), "http://abc.onion");
        assert!(hub_url("ftp://hub.test").is_err());
        assert!(http_url("bare.test").is_err());
        assert!(http_url("https://user@provider.test").is_err());
        let deploy = ["one".into(), "two".into(), "one".into()];
        let nostr = ["two".into(), "three".into(), "four".into()];
        assert_eq!(
            merge_providers(&deploy, &nostr),
            ["one", "two", "three", "four"]
        );
    }
}
