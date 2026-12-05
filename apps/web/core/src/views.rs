//! Records shared with the desktop view's JSON protocol.

use std::collections::HashSet;

use licash::spend::ChainProfile;
use licash_wallet::{Msat, PaymentCode, PaymentNote};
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
    #[error("hub {hub} keeps no note with a payment")]
    NoteUnkept { hub: String },
}

impl Failure {
    pub fn invalid(reason: impl ToString) -> Self {
        Self::Invalid {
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Done,
    Pending,
    Failed,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Sent,
    Received,
    Lightning,
    Invoice,
    Optimized,
}

#[derive(Clone, Serialize)]
pub struct Activity {
    pub id: String,
    pub kind: Kind,
    pub state: Stage,
    pub amount_msat: u64,
    pub fee_msat: u64,
    pub detail: String,
    pub at: Option<i64>,
    pub memo: Option<String>,
    pub from: Option<String>,
    pub code: Option<String>,
}

#[derive(Default, Serialize)]
pub struct Balance {
    pub notes_msat: u64,
    pub notes_pending_msat: u64,
    pub onchain: u64,
    pub moving: u64,
    pub kept: u64,
    pub opening: u64,
    pub covered_msat: u64,
    pub reserved: u64,
    pub fees: u64,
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

#[derive(Default, Serialize)]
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

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Scanned {
    Code {
        amount_msat: Option<u64>,
        notes: bool,
    },
    Visit {
        amount_msat: Option<u64>,
    },
    Bitcoin {
        address: String,
        amount: Option<u64>,
    },
    Payment,
    Invoice {
        amount_msat: u64,
        description: Option<String>,
    },
    Lnurl {
        payee: String,
    },
}

impl From<licash_wallet::Target> for Scanned {
    fn from(target: licash_wallet::Target) -> Self {
        use licash_wallet::Target;
        match target {
            Target::Code { code, notes } => Self::Code {
                amount_msat: code.amount.map(Msat::msat),
                notes,
            },
            Target::Visit { code } => Self::Visit {
                amount_msat: code.amount.map(Msat::msat),
            },
            Target::Bitcoin { address, amount } => Self::Bitcoin { address, amount },
            Target::Payment => Self::Payment,
            Target::Invoice(i) => Self::Invoice {
                amount_msat: i.amount.msat(),
                description: i.description,
            },
            Target::Lnurl { payee } => Self::Lnurl { payee },
        }
    }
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

#[derive(Serialize)]
pub struct LightningInvoice {
    pub hash: String,
    pub hub: String,
    pub amount_msat: u64,
    pub request: Option<String>,
    pub asks_msat: Option<u64>,
    pub state: Stage,
    pub reason: Option<String>,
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

pub fn received_activity(
    received: &licash_wallet::Received,
    note: Option<&PaymentNote>,
) -> Activity {
    let from = note.and_then(|n| n.from.clone()).map(|licash| PaymentCode {
        address: None,
        amount: None,
        silent: None,
        licash: Some(licash),
    });
    Activity {
        id: received.id.clone(),
        kind: Kind::Received,
        state: Stage::Done,
        amount_msat: received.amount.msat(),
        fee_msat: 0,
        detail: received.hub.clone(),
        at: Some(received.received_at),
        memo: note.and_then(|n| n.text.clone()),
        from: from.map(|code| code.to_string()),
        code: None,
    }
}

pub fn lightning_activity(lock: &licash_wallet::Lock, invoice: &str) -> Activity {
    use licash_wallet::LockState;
    let payable = licash_wallet::Payable::read(invoice).ok();
    let asked = payable
        .as_ref()
        .map_or(lock.amount, |p| p.amount)
        .min(lock.amount);
    let expected = lock.amount - asked + lock.fee;
    let (state, detail, fee) = match &lock.state {
        LockState::Paid(_) => (
            Stage::Done,
            lock.hub.clone(),
            lock.cost.map_or(expected, |c| c.saturating_sub(asked)),
        ),
        LockState::Refunded => (
            Stage::Failed,
            lock.failure.clone().unwrap_or_else(|| "refunded".into()),
            lock.cost.unwrap_or_default(),
        ),
        LockState::Abandoned(why) => (Stage::Failed, why.clone(), Msat::ZERO),
        LockState::Locked if lock.via.is_some() && lock.failure.is_some() => (
            Stage::Pending,
            format!(
                "not paid ({}): back after block {}",
                lock.failure.as_deref().unwrap_or_default(),
                lock.expiry
            ),
            expected,
        ),
        _ => (Stage::Pending, lock.hub.clone(), expected),
    };
    Activity {
        id: lock.id.clone(),
        kind: Kind::Lightning,
        state,
        amount_msat: asked.msat(),
        fee_msat: fee.msat(),
        detail,
        at: Some(lock.created_at),
        memo: payable.and_then(|p| p.description),
        from: None,
        code: None,
    }
}

pub fn lightning_invoice(
    invoice: &licash_wallet::Invoice,
    waiting: Option<String>,
) -> LightningInvoice {
    use licash_wallet::InvoiceState;
    let (state, reason) = match &invoice.state {
        InvoiceState::Received => (Stage::Done, None),
        InvoiceState::Canceled(why) => (Stage::Failed, Some(why.clone())),
        _ => (Stage::Pending, waiting),
    };
    let request = invoice.request.clone();
    let asks_msat = request
        .as_deref()
        .and_then(|s| licash_wallet::Payable::read(s).ok())
        .map(|p| p.amount.msat());
    LightningInvoice {
        hash: invoice.hash.clone(),
        hub: invoice.hub.clone(),
        amount_msat: invoice.amount.msat(),
        request,
        asks_msat,
        state,
        reason,
    }
}

pub fn invoice_activity(invoice: &licash_wallet::Invoice) -> Activity {
    let shown = lightning_invoice(invoice, None);
    Activity {
        id: shown.hash,
        kind: Kind::Invoice,
        state: shown.state,
        amount_msat: shown.amount_msat,
        fee_msat: 0,
        detail: shown.reason.unwrap_or(shown.hub),
        at: Some(invoice.received_at.unwrap_or(invoice.created_at)),
        memo: invoice.memo.clone(),
        from: None,
        code: None,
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

pub fn merge_providers(user: &[String], deploy: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    user.iter()
        .chain(deploy)
        .filter(|url| seen.insert(url.as_str()))
        .cloned()
        .collect()
}

/// `code` without the wallet's Nostr mailbox, which the wallet's code names
/// whenever a hub names relays: until the web wallet reads its mailbox,
/// payers who mailed it payments would never see them collected.
pub fn without_mailbox(mut code: PaymentCode) -> PaymentCode {
    if let Some(licash) = code.licash.as_mut() {
        licash.mailbox = None;
    }
    code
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
        let receipt = licash_wallet::Received {
            id: "p".into(),
            hub: "hub".into(),
            amount: Msat::from_msat(3),
            received_at: 21,
        };
        keys(
            received_activity(&receipt, None),
            &[
                "id",
                "kind",
                "state",
                "amount_msat",
                "fee_msat",
                "detail",
                "at",
                "memo",
                "from",
                "code",
            ],
        );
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
            LightningInvoice {
                hash: "hash".into(),
                hub: "hub".into(),
                amount_msat: 2,
                request: None,
                asks_msat: None,
                state: Stage::Pending,
                reason: None,
            },
            &[
                "hash",
                "hub",
                "amount_msat",
                "request",
                "asks_msat",
                "state",
                "reason",
            ],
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
        let variants: [(Scanned, &str, &[&str]); 6] = [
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
        ];
        for (scanned, variant, expected) in variants {
            let value = serde_json::to_value(scanned).unwrap();
            assert_eq!(value["type"], variant);
            keys(value, expected);
        }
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
    fn normalizes_urls_and_merges_providers_in_user_order() {
        assert_eq!(hub_url(" hub.test:9000 ").unwrap(), "https://hub.test:9000");
        assert_eq!(hub_url("abc.onion/hub/").unwrap(), "http://abc.onion/hub");
        assert_eq!(hub_url("http://abc.onion").unwrap(), "http://abc.onion");
        assert!(hub_url("ftp://hub.test").is_err());
        assert!(http_url("bare.test").is_err());
        assert!(http_url("https://user@provider.test").is_err());
        let user = ["one".into(), "two".into(), "one".into()];
        let deploy = ["two".into(), "three".into(), "four".into()];
        assert_eq!(
            merge_providers(&user, &deploy),
            ["one", "two", "three", "four"]
        );
    }

    #[test]
    fn a_code_of_the_web_wallet_names_no_mailbox() {
        use licash::address::OwnerKeys;
        use licash_wallet::{HubId, LicashCode};
        let code = PaymentCode {
            address: None,
            amount: None,
            silent: None,
            licash: Some(LicashCode {
                network: ChainProfile::Core30DefaultRegtest,
                address: OwnerKeys::from_seed(&[1; 32]).unwrap().address(),
                mailbox: Some([7; 32]),
                hubs: vec![HubId([1; 16])],
                locations: vec![(HubId([1; 16]), "http://127.0.0.1:38338".into())],
            }),
        };
        let stripped = without_mailbox(code.clone());
        let (before, after) = (
            code.licash.as_ref().unwrap(),
            stripped.licash.as_ref().unwrap(),
        );
        assert_eq!(after.mailbox, None);
        assert_eq!(
            (&after.hubs, &after.locations),
            (&before.hubs, &before.locations)
        );
        let read: PaymentCode = stripped.to_string().parse().unwrap();
        assert_eq!(read.licash.unwrap().mailbox, None);
        assert_ne!(stripped.to_string(), code.to_string());
    }
}
