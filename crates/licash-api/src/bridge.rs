//! A Licash bridge's management API: a wallet of its own that pays and
//! takes Lightning payments for Nostr Wallet Connect clients, out of
//! accounts it keeps for their owners, custodially.
//!
//! An account is a key: each request but [`INFO`] is a [`Signed`] body
//! by it, POSTed. A wallet derives the key from its seed for each bridge,
//! so that one wallet's accounts at two bridges are not linked by it.
//! Amounts are in millisatoshis, as NIP-47 has them and Licash notes
//! are counted. Those of notes are named `_msat` on the wire, as they
//! were in whole satoshis before.

use licash::amount::Msat;
use serde::{Deserialize, Serialize};

use crate::{Code, Fee, Hex, Problem};

/// GET: the bridge's [`Info`].
pub const INFO: &str = "/v1/bridge/info";
/// [`Register`]: an account for the signing key. Answers [`Account`].
pub const REGISTER: &str = "/v1/bridge/register";
/// [`Empty`]: the signing key's [`Account`].
pub const ACCOUNT: &str = "/v1/bridge/account";
/// [`Connect`]: a new NWC connection, [`Connected`].
pub const CONNECT: &str = "/v1/bridge/connect";
/// [`Revoke`]: a connection revoked, answering its [`Connection`].
pub const REVOKE: &str = "/v1/bridge/revoke";
/// [`TopUp`]: an invoice crediting the account once paid, [`Invoice`].
pub const TOP_UP: &str = "/v1/bridge/top-up";
/// [`Withdraw`]: an invoice paid out of the account, [`Payment`].
pub const WITHDRAW: &str = "/v1/bridge/withdraw";
/// [`Deposit`]: notes paid into the account, [`Deposited`].
pub const DEPOSIT: &str = "/v1/bridge/deposit";
/// [`Payout`]: notes paid out of the account to a Licash code,
/// [`PaidOut`].
pub const PAYOUT: &str = "/v1/bridge/payout";
/// [`DustDonation`]: a balance too small to pay out, given to the
/// bridge's operator, [`DustDonated`].
pub const DUST_DONATION: &str = "/v1/bridge/dust-donation";
/// [`Username`]: the account named, [`Account`].
pub const USERNAME: &str = "/v1/bridge/username";
/// [`ZapKey`]: the account's zap key set or cleared, [`Account`].
pub const ZAP_KEY: &str = "/v1/bridge/zap-key";
/// [`Empty`]: the bridge frozen for good, paying nothing out, and its
/// notes sealed to the signing key, its owner's, for its wallet to claim
/// in a recovery should its hub stop cooperating: [`Exported`]. Of a
/// bridge for its owner alone.
pub const EXPORT: &str = "/v1/bridge/export";

/// How far a [`Signed`] request's time may be from the bridge's, in
/// seconds, either way.
pub const MAX_SKEW: i64 = 300;

/// What a bridge is, and on what terms it keeps accounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The Bitcoin network its hub is on.
    pub network: String,
    /// The hub its wallet pays and is paid through.
    pub hub: String,
    /// The Nostr key its NWC service answers as, in hex.
    pub nostr: String,
    /// The relays its NWC service listens on.
    pub relays: Vec<String>,
    /// Whether anyone may register an account, or only its owner, paired
    /// once.
    pub open: bool,
    /// The most an account may hold, if bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_balance: Option<u64>,
    /// The most one payment may be, if bounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_payment: Option<u64>,
    /// Its swap provider's fee on receiving, which a payment to an account
    /// pays out of its amount.
    pub receive_fee: Fee,
    /// The domain of its Lightning Addresses, if it serves them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightning_address: Option<String>,
}

/// A bridge's URL as wallets and bridges name it, which a [`Signed`]
/// request is addressed to: `http` or `https`, the scheme and host in
/// lowercase, no trailing slash, no query or fragment. None if `url` is
/// none such.
pub fn audience(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let bad = |c: char| c.is_whitespace() || c.is_control() || "?#@\\".contains(c);
    if !(scheme == "http" || scheme == "https") || authority.is_empty() || url.contains(bad) {
        return None;
    }
    Some(format!(
        "{scheme}://{}{path}",
        authority.to_ascii_lowercase()
    ))
}

/// A request body, `request` as JSON, signed by `key` at `at` for the
/// path it is POSTed to, at the bridge at `audience` ([`audience`]): a
/// bridge answers none addressed to another, so that one a bridge got
/// signed cannot be replayed at another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    /// An x-only public key.
    pub key: Hex,
    /// The URL of the bridge it is for, as [`audience`] has it.
    pub audience: String,
    /// Unix seconds.
    pub at: i64,
    pub request: String,
    /// BIP340, over [`Signed::digest`].
    pub signature: Hex,
}

impl Signed {
    /// `request`, JSON, signed with `secret` for `path` of the bridge at
    /// `audience` ([`audience`]) at `at`.
    pub fn sign(
        secret: &[u8; 32],
        audience: &str,
        path: &str,
        at: i64,
        request: String,
    ) -> Result<Self, Problem> {
        let scalar = licash::crypto::ScalarBytes(*secret)
            .to_scalar()
            .map_err(|_| Problem::invalid("not a secret key"))?;
        let audience =
            self::audience(audience).ok_or_else(|| Problem::invalid("not a bridge URL"))?;
        let digest = Self::digest(&audience, path, at, &request);
        let signature = licash::crypto::schnorr_sign(&scalar, &digest)
            .map_err(|_| Problem::invalid("not a secret key"))?;
        Ok(Self {
            key: Hex(licash::crypto::x_only_pub(&scalar).to_vec()),
            audience,
            at,
            request,
            signature: Hex(signature.0.to_vec()),
        })
    }

    /// What is signed: the audience, the path, the time and the request,
    /// tagged.
    pub fn digest(audience: &str, path: &str, at: i64, request: &str) -> [u8; 32] {
        licash::crypto::tagged_hash(
            "licash/bridge/request/v2",
            &[
                audience.as_bytes(),
                &[0],
                path.as_bytes(),
                &[0],
                &at.to_be_bytes(),
                request.as_bytes(),
            ],
        )
    }

    /// The key that signed it for `path`, within [`MAX_SKEW`] of `now`,
    /// if it is for one of `audiences`, the URLs of the bridge verifying
    /// it as [`audience`] has them.
    pub fn verify(&self, audiences: &[String], path: &str, now: i64) -> Result<[u8; 32], Problem> {
        if !audiences.contains(&self.audience) {
            return Err(Problem::invalid(
                "a request for another bridge than this one: its URL is not one this bridge is at",
            ));
        }
        if self.at.abs_diff(now) > MAX_SKEW.unsigned_abs() {
            return Err(Problem::invalid(
                "a request signed too long ago, or ahead: check the clock",
            ));
        }
        let key: [u8; 32] = self.key.array("key")?;
        let signature = licash::crypto::Signature(self.signature.array("signature")?);
        let digest = Self::digest(&self.audience, path, self.at, &self.request);
        licash::crypto::schnorr_verify(&key, &digest, &signature)
            .map_err(|_| Problem::invalid("a request not signed by its key"))?;
        Ok(key)
    }
}

/// A request of nothing but its signer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empty {}

/// Register the signing key's account. At a bridge not [`Info::open`],
/// only with the pairing code its operator was given, once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Register {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<String>,
}

/// What a connection may do: pay invoices, or ask for them. A connection
/// that only receives is what Stacker News and the like take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Pay,
    Receive,
}

/// How often a [`Budget`] starts again, from the connection's making.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Daily,
    Weekly,
    Monthly,
    Yearly,
    Never,
}

impl Period {
    /// Its length in seconds, if it renews: a month of 30 days, a year
    /// of 365.
    pub fn seconds(self) -> Option<i64> {
        const DAY: i64 = 86_400;
        match self {
            Self::Daily => Some(DAY),
            Self::Weekly => Some(7 * DAY),
            Self::Monthly => Some(30 * DAY),
            Self::Yearly => Some(365 * DAY),
            Self::Never => None,
        }
    }
}

/// The most a connection pays in each period, fees included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub amount: u64,
    pub period: Period,
}

/// What a connection that may pay is held to unless its owner sets another
/// budget: 10,000 sat a week. The bridge applies it to a [`Connect`] with
/// none, so no client makes a paying connection that is unlimited by
/// forgetting to ask for a limit.
pub const DEFAULT_BUDGET: Budget = Budget {
    amount: 10_000_000,
    period: Period::Weekly,
};

/// Make an NWC connection, of a fresh key the bridge draws.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connect {
    /// What the owner calls it: the app it is for.
    pub name: String,
    pub permissions: Vec<Permission>,
    /// The most one payment may be, fees included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_payment: Option<u64>,
    /// What it may pay in each period. None means [`DEFAULT_BUDGET`] for a
    /// connection that may pay; one that only receives has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

/// An NWC connection, and where its budget stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// Its client's Nostr key, in hex.
    pub key: String,
    pub name: String,
    pub permissions: Vec<Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_payment: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// Paid in its budget's current period, fees and payments under way
    /// included.
    pub spent: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    pub revoked: bool,
    pub created_at: i64,
}

/// A connection made: `uri`, `nostr+walletconnect://`, carries its secret,
/// which the bridge keeps no copy of. Shown once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connected {
    pub connection: Connection,
    pub uri: String,
}

/// Revoke the connection of `key`, for good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revoke {
    pub key: String,
}

/// An account: its balance, connections and latest payments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub balance: u64,
    /// Held for payments under way, out of the balance.
    pub reserved: u64,
    pub connections: Vec<Connection>,
    /// Newest first, at most 50.
    pub activity: Vec<Activity>,
    /// Its Lightning Address, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightning_address: Option<String>,
    /// The Nostr key, in hex, whose zaps its Lightning Address takes, if
    /// the owner set one: without, it takes none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zap_key: Option<String>,
    /// The most, in msat, that a notes [`PAYOUT`] of this account pays
    /// now, its fee on top within the balance: what withdraws it all but
    /// for what no whole payout holds. None if none can be paid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawable: Option<u64>,
    /// The whole balance, in msat, offered to donate to the bridge's
    /// operator ([`DUST_DONATION`]): only when it is no more than the
    /// least fee a payout costs at the bridge's hub, so that none can pay
    /// any of it, and no more than [`crate::DUST_DONATION_MOST`]; none is
    /// under way, and the bridge is not frozen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dust: Option<u64>,
}

/// Where a payment or an invoice stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Settled,
    Failed,
    Expired,
}

/// Which way a payment went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Incoming,
    Outgoing,
}

/// A payment out of an account, or an invoice paying into it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub direction: Direction,
    pub state: State,
    /// The payment hash, in hex.
    pub hash: String,
    pub invoice: String,
    /// What the invoice asks.
    pub amount: u64,
    /// Outgoing: what was paid on top. Incoming: what the hub kept of it.
    pub fee: u64,
    /// The connection it was over, if any: a top-up or withdrawal is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preimage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<i64>,
    /// An outgoing line that is a [`DustDonation`]: no payment was made,
    /// and no fee.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dust_donation: bool,
}

/// Notes paid into the signing key's account at the bridge's hub, of
/// `amount`: without `payment`, where to pay them, the deposit
/// admitted within the bridge's limits; with it, the payment of them, to
/// the code answered, its note saying [`deposit_note`] of the signing key.
/// Credited once, what it pays the bridge, whoever sends it: the same
/// payment again answers the same deposit.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Deposit {
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment: Option<crate::Payment>,
}

/// Where a [`Deposit`] is paid, and once it is, what it credited.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deposited {
    /// The hub the bridge is paid at.
    pub hub: String,
    /// The bridge's Licash code there.
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credited: Option<Credited>,
}

/// A deposit credited: its payment's id, in hex, and what it credited.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credited {
    pub id: String,
    pub amount: Msat,
}

/// What the note of a [`Deposit`]'s payment says, for the account of
/// `key`, in hex: only its payer and the bridge can seal it, so no one
/// else, its hub included, has it credit another account.
pub fn deposit_note(key: &str) -> String {
    format!("{DEPOSIT_NOTE_PREFIX}{key}")
}

const DEPOSIT_NOTE_PREFIX: &str = "licash bridge deposit ";

/// Whether `text` is the note of a [`Deposit`]'s payment, whichever account
/// it names ([`deposit_note`]).
pub fn is_deposit_note(text: &str) -> bool {
    text.starts_with(DEPOSIT_NOTE_PREFIX)
}

/// Pay `amount` of notes out of the signing key's account to `code`,
/// a Licash code at the bridge's hub, once: under `id`, 32 bytes in hex
/// that the payer picks, the same again answering the same payout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payout {
    pub id: String,
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    pub code: String,
}

/// Where a [`Payout`] stands: once made, its payment, for its payee to
/// take, which the hub keeps for it too.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaidOut {
    pub id: String,
    pub state: State,
    pub amount: Msat,
    /// What the bridge's hub took on top, once made.
    pub fee: Msat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment: Option<crate::Payment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// Give the whole balance of the signing key's account to the bridge's
/// operator: no fee, once, under `id`, 32 bytes in hex that the owner
/// picks, the same again answering the same donation. Refused unless
/// `amount` is the account's [`Account::dust`] now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DustDonation {
    pub id: String,
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
}

/// A [`DustDonation`] made: debited from the account at once, and listed
/// in its activity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DustDonated {
    pub id: String,
    pub amount: Msat,
    /// Unix seconds.
    pub created_at: i64,
}

/// An invoice paying `amount` into the signing key's account, less its
/// hub's receive fee.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopUp {
    pub amount: u64,
}

/// An invoice to pay into an account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invoice {
    pub invoice: String,
    pub hash: String,
    pub amount: u64,
    /// What the account is credited once it is paid.
    pub credits: u64,
    pub expires_at: i64,
}

/// Pay `invoice` out of the signing key's account, for at most `max_fee`
/// on top if given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Withdraw {
    pub invoice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fee: Option<u64>,
}

/// The notes of a frozen bridge, sealed to a wallet's key there
/// ([`EXPORT`]): what they are worth; and the locks of its
/// payments under way whose refunds it seals with them, and what those
/// are worth, none from a bridge sealing no lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exported {
    pub export: Hex,
    pub notes: u64,
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    #[serde(default)]
    pub locks: u64,
    #[serde(default, rename = "locked_msat")]
    pub locked: Msat,
}

/// A payment out of an account, as it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payment {
    pub state: State,
    pub hash: String,
    pub amount: u64,
    pub fee: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preimage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// Name the account's Lightning Address `username`, at a bridge serving
/// them ([`Info::lightning_address`]), or none. Of `a-z`, `0-9`, `-`, `_`
/// and `.`, at most 64.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Username {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Set the Nostr key, `zap_key` in hex (32 bytes, x-only), that the
/// account's Lightning Address takes zaps for, or none. A zap request
/// naming another key is refused, and the address is offered for zaps only
/// while a key is set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZapKey {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zap_key: Option<String>,
}

/// A refusal for an account's reasons: not registered, not its
/// connection, short of its balance or outside the bridge's limits.
pub fn declined(message: impl Into<String>) -> Problem {
    Problem::new(Code::Declined, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deposit_note_is_known_for_any_key_and_only_for_it() {
        assert!(is_deposit_note(&deposit_note(&"ab".repeat(32))));
        assert!(is_deposit_note(&deposit_note("")));
        assert!(!is_deposit_note("licash bridge deposited"));
        assert!(!is_deposit_note("for the rent, licash bridge deposit x"));
    }
}
