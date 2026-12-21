//! The swap provider API, version 1: a provider swaps notes at one hub for
//! notes at another, atomically, with a timed lock at each: point locks, and
//! hash locks for Lightning, and either kind for Bitcoin.
//!
//! | Path | Body | Answer |
//! |------|------|--------|
//! | `GET /v1/swaps/info` |  | [`Info`] |
//! | `POST /v1/swaps`     | [`Request`] | [`Swap`] |
//! | `GET /v1/swaps/{id}` |  | [`Swap`] |
//! | `POST /v1/swaps/chain` | [`ChainRequest`] | [`ChainSwap`] |
//! | `POST /v1/swaps/private/deposit` | [`private::Deposit`] | [`crate::Depositing`] |
//! | `POST /v1/swaps/private/deposit/{hash}/challenge` | | [`private::Challenge`] |
//! | `POST /v1/swaps/private/deposit/{hash}/prove` | [`private::Proof`] | [`crate::ReceiveStatus`] |
//! | `POST /v1/swaps/private/payout` | `Authorized<ChainRequest>` | [`ChainSwap`] |
//! | `POST /v1/swaps/private/payout/{id}/status` | `Authorized<()>` | [`ChainSwap`] |
//! | `POST /v1/swaps/private/payout/{id}/sign` | `Authorized<PtlcSign>` | [`PtlcReply`] |
//! | `POST /v1/swaps/ptlc/payout` | [`ChainRequest`] | [`ChainSwap`] |
//! | `POST /v1/swaps/ptlc/payout/{id}` | [`PtlcSign`] | [`PtlcReply`] |
//! | `POST /v1/swaps/ptlc/deposit` | [`SplitDeposit`] | [`crate::Depositing`] |
//! | `POST /v1/swaps/ptlc/deposit/{hash}` | [`PtlcSign`] | [`PtlcReply`] |
//! | `GET /v1/swaps/ptlc/deposit/{hash}` | | [`Tickets`] |
//! | `GET /v1/swaps/chain/{id}` |  | [`ChainSwap`] |
//! | `POST /v1/swaps/chain/{id}/cosign` | [`PayoutCosign`] | [`crate::CosignPart`] |
//! | `POST /v1/swaps/lightning` | [`LightningRequest`] | [`LightningSwap`] |
//! | `GET /v1/swaps/lightning/{id}` |  | [`LightningSwap`] |
//! | `POST /v1/swaps/lightning-quote` | [`LightningQuote`] | [`LightningQuoted`] |
//! | `POST /v1/swaps/release` | [`ReleaseRequest`] | [`Released`] |
//! | `POST /v1/swaps/receive` | [`ReceiveRequest`] | [`crate::Receiving`] |
//! | `GET /v1/swaps/receive/{hash}` |  | [`crate::ReceiveStatus`] |
//! | `POST /v1/swaps/deposit` | [`DepositRequest`] | [`crate::Depositing`] |
//! | `GET /v1/swaps/deposit/{hash}` |  | [`crate::ReceiveStatus`] |
//! | `POST /v1/swaps/deposit/{hash}` | [`crate::Funding`] | [`crate::ReceiveStatus`] |
//! | `POST /v1/swaps/deposit/{hash}/cosign` | [`crate::CosignStart`] | [`crate::CosignOffer`] |
//! | `POST /v1/swaps/deposit/{hash}/sweep` | [`crate::Cosigned`] | `{}` |
//! | `GET /v1/lnurlp/{code}` |  | LNURL-pay request (LUD-06) |
//! | `GET /v1/lnurlp/{code}/callback?amount=` |  | invoice (LUD-06) |
//! | `POST /v1/names` | [`NameRequest`] | [`Named`] |
//! | `GET /.well-known/lnurlp/{name}` |  | LNURL-pay request (LUD-16) |
//! | `GET /.well-known/lnurlp/{name}/callback?amount=` |  | invoice (LUD-16) |
//!
//! The routes of donations and names are served only by a provider taking
//! donations ([`Info::donations`]). Besides these, a provider answers
//! `GET /health` with `ok`.
//!
//! A swap of notes is of point locks only. The client draws a scalar `t` and
//! a tweak `d`, locks, at hub `from`, the amount and the provider's fee to
//! [`Info::address`] under the point of `t`, then asks for the swap with
//! `d`. Once the provider checked that lock, it locks the amount at hub
//! `to` to the client under the point of `t + d`, expiring [`Info::margin`]
//! blocks earlier at least. The client claims that lock with `t + d`, which
//! its hub then shows the provider, who learns `t` and claims the client's
//! lock with it. A lock unclaimed is refunded once expired: if the provider
//! never locks, or the client never claims, each gets its own notes back.
//!
//! A provider with [`Info::chain`] pays notes out on Bitcoin under hashes:
//! the client locks a coin's value and the provider's fee to it at hub
//! `from` under a hash, and the provider locks a coin on chain under it
//! (licash_onchain's `Htlc`: the client's key and the preimage claim it,
//! the provider's key takes it back after its timeout). The client's claim
//! pays its payee, and shows the provider the preimage it claims the
//! client's lock with.
//!
//! A provider with [`Info::lightning`] pays Lightning invoices from its own
//! node under hashes: the client locks the invoice's amount and the
//! provider's fee to it at hub `from`, under the invoice's hash, and the
//! provider pays the invoice along routes whose timelock ends
//! [`Lightning::slack`] blocks before that lock expires. The preimage the
//! payment buys claims the client's lock. When the invoice is a hub's,
//! asked for by a wallet under a hash of its own, that wallet claims what
//! the hub locks to it with its own preimage: notes at one hub pay notes at
//! another, with no notes of the provider at the other. A payment that
//! fails leaves the client's lock to be refunded once expired.
//!
//! A swap the provider will not carry out, or never took, leaves the
//! client's lock to expire. A provider naming [`FEATURE_RELEASE`] gives
//! the lock up on request ([`RELEASE`]): it answers its
//! [`licash::release::Release`] of the notes the lock pays it, once sure no
//! operation of its own can still claim the lock, and never claims it
//! afterward. The client adds its own and has the hub refund the lock at
//! once ([`crate::REFUND_RELEASED`]). A provider refuses a lock it has
//! locked, paid or started to pay for.
//!
//! Hubs are named by their addresses ([`crate::Info::address`]), as client
//! and provider may reach one hub at different URLs. Anything else is a
//! [`Problem`]; [`crate::Code::Declined`] when the provider takes no such
//! swap.

use licash::{address::Address, amount::Msat, crypto::ScalarBytes, spend::ProposalId};
use serde::{Deserialize, Serialize};

use crate::{Fee, Funding, Hex, Pinned, Problem};

pub mod private;

pub const SWAPS: &str = "/v1/swaps";
pub const SWAPS_INFO: &str = "/v1/swaps/info";
/// The path of [`swap_state`], as a route.
pub const SWAP_STATE: &str = "/v1/swaps/{id}";
pub const CHAIN_SWAPS: &str = "/v1/swaps/chain";
pub const FEATURE_PTLC: &str = "ptlc-v1";
pub const PTLC_PAYOUT: &str = "/v1/swaps/ptlc/payout";
pub const PTLC_PAYOUT_SIGN: &str = "/v1/swaps/ptlc/payout/{id}";
pub const PTLC_DEPOSIT: &str = "/v1/swaps/ptlc/deposit";
pub const PTLC_DEPOSIT_SIGN: &str = "/v1/swaps/ptlc/deposit/{hash}";

/// One payment at the deposit's hub, in satoshis including the payout fee.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitPayment {
    pub address: Address,
    pub amount: u64,
}

/// One Bitcoin deposit paying up to eight point locks. `blocks` is the
/// requested lock window, including time to request and claim every payout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitDeposit {
    pub hub: Address,
    pub point: Hex,
    pub refund: Hex,
    pub blocks: u32,
    pub payments: Vec<SplitPayment>,
}

impl SplitDeposit {
    pub fn point(&self) -> Result<[u8; 33], Problem> {
        let bytes = self.point.array("point")?;
        if !matches!(bytes[0], 2 | 3) || licash::crypto::Point(bytes).to_projective().is_err() {
            return Err(Problem::invalid("invalid deposit point"));
        }
        Ok(bytes)
    }

    /// Also used with the existing funding and status endpoints.
    pub fn id(&self) -> Result<[u8; 32], Problem> {
        Ok(licash::crypto::tagged_hash(
            "licash/swaps/point/v1",
            &[&self.point()?],
        ))
    }
}

/// The client supplies the unsigned payout claim. The provider chooses the
/// deposit sweep. A restart before Finish requires a new exchange of nonces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum PtlcSign {
    Start {
        tx: Option<Hex>,
    },
    Finish {
        session: Hex,
        nonce: Hex,
        partial: Hex,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum PtlcReply {
    Offer {
        session: Hex,
        tx: Hex,
        nonce: Hex,
    },
    /// The encrypted signature is returned only to payout clients.
    Signed {
        tx: Hex,
        adaptor: Option<Hex>,
    },
}

/// Delivered privately to the depositor in request order. Only `lock`
/// needs to be forwarded to the corresponding payout provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    pub lock: Hex,
    pub offset: Hex,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tickets {
    pub expiry: u32,
    pub tickets: Vec<Ticket>,
}
/// The path of [`chain_swap_state`], as a route.
pub const CHAIN_SWAP_STATE: &str = "/v1/swaps/chain/{id}";
/// The path of [`chain_swap_cosign`], as a route: POST.
pub const CHAIN_SWAP_COSIGN: &str = "/v1/swaps/chain/{id}/cosign";
/// Where invoices are paid over Lightning ([`LightningRequest`]).
pub const LIGHTNING_SWAPS: &str = "/v1/swaps/lightning";
/// The path of [`lightning_swap_state`], as a route.
pub const LIGHTNING_SWAP_STATE: &str = "/v1/swaps/lightning/{id}";
/// Where a wallet asks, locking nothing, whether the provider would pay an
/// invoice for its lock at a hub ([`LightningQuote`]), at a provider naming
/// [`FEATURE_LIGHTNING_QUOTE`]: answered [`LightningQuoted`], or declined
/// as the payment itself would be.
pub const LIGHTNING_QUOTE: &str = "/v1/swaps/lightning-quote";

/// Where a client asks a provider naming [`FEATURE_RELEASE`] to give up the
/// lock it made, which the provider will not use ([`ReleaseRequest`]):
/// answered [`Released`], or a [`Problem`]: [`crate::Code::Declined`] if the
/// provider may still use the lock.
pub const RELEASE: &str = "/v1/swaps/release";

/// Where a wallet asks a provider for an invoice paying it in notes
/// ([`ReceiveRequest`], [`Info::receive`]).
pub const RECEIVES: &str = "/v1/swaps/receive";
/// The path of [`receive_state`], as a route.
pub const RECEIVE_STATE: &str = "/v1/swaps/receive/{hash}";

/// Where a wallet asks a provider for a deposit on Bitcoin paid on in notes
/// ([`DepositRequest`], [`Info::deposits`]).
pub const DEPOSITS: &str = "/v1/swaps/deposit";
/// The path of [`deposit_state`], as a route: where the deposit stands,
/// and where its wallet tells the provider of its payment.
pub const DEPOSIT_STATE: &str = "/v1/swaps/deposit/{hash}";
/// The path of [`deposit_cosign`], as a route: POST.
pub const DEPOSIT_COSIGN: &str = "/v1/swaps/deposit/{hash}/cosign";
/// The path of [`deposit_sweep`], as a route: POST.
pub const DEPOSIT_SWEEP: &str = "/v1/swaps/deposit/{hash}/sweep";

/// Where a provider taking donations ([`Info::donations`]) serves the
/// LNURL-pay request (LUD-06) of donations to the wallet of a Licash code,
/// its text in place of `{code}`.
pub const DONATE: &str = "/v1/lnurlp/{code}";
/// Where a payer asks for the invoice of a donation (LNURL-pay's callback),
/// its amount in millisatoshis as `?amount=`.
pub const DONATE_CALLBACK: &str = "/v1/lnurlp/{code}/callback";

/// Where a wallet registers the name of its Lightning Address of donations
/// at a provider serving them ([`Donations::names`]): [`NameRequest`],
/// answered [`Named`]. A new name costs [`Donations::name_fee`], if any.
pub const NAMES: &str = "/v1/names";
/// Where a provider serves the LNURL-pay request (LUD-16) of the Lightning
/// Address `{name}@` its [`Donations::names`], and its invoices.
pub const NAMED: &str = "/.well-known/lnurlp/{name}";
pub const NAMED_CALLBACK: &str = "/.well-known/lnurlp/{name}/callback";

/// A wallet's code, to be paid donations at the Lightning Address of the
/// name made of it ([`NAMES`]).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NameRequest {
    pub code: String,
    /// A payment to the provider's address of at least its
    /// [`Donations::name_fee`], for a new name: none for one registered
    /// already, or where names are free. Its note must prove the code
    /// asked, which only the payer's wallet of that code can make: the
    /// payment is declined, nothing taken, for any other code, so that a
    /// hub or anyone seeing it cannot spend it on a name of their own.
    /// The same payment again registers the same name, never another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment: Option<crate::Payment>,
}

/// The name a code's Lightning Address of donations is under, registered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
}

/// The URL of [`DONATE`] for `code` at the provider whose public URL is
/// `base` ([`Donations::url`]).
pub fn donation_url(base: &str, code: &str) -> String {
    format!(
        "{}{}",
        base.trim_end_matches('/'),
        DONATE.replace("{code}", code)
    )
}

/// Where the swap of the client's lock `id` stands.
pub fn swap_state(id: &ProposalId) -> String {
    format!("{SWAPS}/{}", hex::encode(id.as_bytes()))
}

/// Where the payout of the client's lock `id` stands.
pub fn chain_swap_state(id: &ProposalId) -> String {
    format!("{CHAIN_SWAPS}/{}", hex::encode(id.as_bytes()))
}

/// Where the invoice payment for the client's lock `id` stands.
pub fn lightning_swap_state(id: &ProposalId) -> String {
    format!("{LIGHTNING_SWAPS}/{}", hex::encode(id.as_bytes()))
}

/// Seconds after which a provider forgets a receipt or deposit canceled
/// having never locked anything, as never asked: asked where it stands
/// since, it knows none ([`crate::Code::UnknownLock`]). A wallet asking
/// of one older finds it canceled.
pub const FORGOTTEN_AFTER: i64 = 30 * 24 * 60 * 60;

/// Where the receipt over Lightning under `hash` stands at a provider.
pub fn receive_state(hash: &[u8; 32]) -> String {
    format!("{RECEIVES}/{}", hex::encode(hash))
}

/// Where the deposit under `hash` stands at a provider.
pub fn deposit_state(hash: &[u8; 32]) -> String {
    format!("{DEPOSITS}/{}", hex::encode(hash))
}

/// Where a wallet paid the notes of its deposit under `hash`, at a provider
/// naming [`FEATURE_COSIGN`], starts the provider's claim of the deposit's
/// coin by its key path ([`crate::CosignStart`]): answered the claim and
/// the provider's part of its signature ([`crate::CosignOffer`]).
pub fn deposit_cosign(hash: &[u8; 32]) -> String {
    format!("{DEPOSITS}/{}/cosign", hex::encode(hash))
}

/// Where a wallet hands the provider its claim of the deposit's coin under
/// `hash` by its key path, signed whole ([`crate::Cosigned`]): answered
/// `{}` once kept.
pub fn deposit_sweep(hash: &[u8; 32]) -> String {
    format!("{DEPOSITS}/{}/sweep", hex::encode(hash))
}

/// Where a wallet tells the provider the preimage of the payout of its
/// lock `id` with its claim of the payout's coin by the key path
/// ([`PayoutCosign`]), at a provider naming [`FEATURE_COSIGN`]: answered
/// the provider's part of the claim's signature ([`crate::CosignPart`]).
/// Told the preimage, the provider never takes the coin back.
pub fn chain_swap_cosign(id: &ProposalId) -> String {
    format!("{CHAIN_SWAPS}/{}/cosign", hex::encode(id.as_bytes()))
}

/// [`crate::FEATURE_COSIGN`], of a provider: it signs a wallet's claim of a
/// payout's coin by its key path once told its preimage
/// ([`chain_swap_cosign`]), and claims a deposit's coin by its key path,
/// signed with the wallet it paid in notes ([`deposit_cosign`]).
pub const FEATURE_COSIGN: &str = crate::FEATURE_COSIGN;

/// A wallet's claim of a payout's coin by its key path, unsigned
/// (consensus bytes), the preimage of the payout's hash (32 bytes), and
/// the wallet's public nonce (MuSig2, 66 bytes): the provider signs last.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayoutCosign {
    pub preimage: Hex,
    pub tx: Hex,
    pub nonce: Hex,
}

impl PayoutCosign {
    pub fn preimage(&self) -> Result<[u8; 32], Problem> {
        self.preimage.array("preimage")
    }

    pub fn nonce(&self) -> Result<[u8; 66], Problem> {
        self.nonce.array("nonce")
    }
}

/// What a provider swaps, and on what terms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    /// The address the client's lock pays.
    pub address: Address,
    /// Its fee on the amount swapped, which the client's lock pays on top.
    pub fee: Fee,
    /// The least and the most it swaps.
    #[serde(rename = "min_msat")]
    pub min: Msat,
    #[serde(rename = "max_msat")]
    pub max: Msat,
    /// Its lock expires this many blocks before the client's, at least, at
    /// every hub: the most of [`Hub::margin`].
    pub margin: u32,
    /// The hubs it swaps between.
    pub hubs: Vec<Hub>,
    /// The key it announces itself under on Nostr, x-only in hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nostr: Option<String>,
    /// What it pays out on Bitcoin, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<Chain>,
    /// What it pays over Lightning, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightning: Option<Lightning>,
    /// The donations it takes over Lightning for the wallets of Licash
    /// codes, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub donations: Option<Donations>,
    /// The payments over Lightning it takes for wallets, paid on in notes
    /// at a hub it swaps at, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receive: Option<Receives>,
    /// The deposits on Bitcoin it takes for wallets, paid on in notes at a
    /// hub it swaps at, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deposits: Option<Deposits>,
    /// What it takes beyond this version of the protocol, by name, such
    /// as a later way of paying for swaps: a client uses one only if it
    /// names it. Empty from older providers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

impl Info {
    /// The hub at `address`, if the provider swaps there.
    pub fn hub(&self, address: &Address) -> Option<&Hub> {
        self.hubs.iter().find(|h| h.address == *address)
    }

    /// Blocks its lock at `hub` expires before the client's, at least.
    pub fn margin_at(&self, hub: &Hub) -> u32 {
        hub.margin.unwrap_or(self.margin)
    }
}

/// A hub a provider swaps at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hub {
    pub address: Address,
    /// The most it locks to a client there now.
    #[serde(rename = "max_msat")]
    pub max: Msat,
    /// Its lock there expires this many blocks before the client's, at
    /// least; [`Info::margin`] if not given. A provider that is not the
    /// hub learns the preimage from it only by forcing it out on Bitcoin,
    /// so this covers the hub's response window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<u32>,
    /// The most of this hub's notes it takes in now, for swaps out of it,
    /// payouts and invoices paid from it: none if it does not say, as
    /// providers older than its telling, or takes them without limit.
    /// Unknown is not zero.
    #[serde(
        rename = "takes_msat",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub takes: Option<Msat>,
    /// The hub's keysets as the provider's wallet keeps them, with the
    /// hub's proof: what a wallet compares with the keysets it keeps of
    /// the same hub. None from providers older than its telling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Pinned>,
}

/// What a provider pays out on Bitcoin: coins it locks to clients on
/// chain, for their locks at any of its hubs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chain {
    /// Its fee on a coin's value, which the client's lock pays on top.
    pub fee: Fee,
    /// What the client's lock pays on top for the miners of the coin, in
    /// satoshis.
    pub miner: u64,
    /// The fee rate it judges a claim confirms at soon, in sat per 1000
    /// virtual bytes: a hint, which a client budgets its claim at at least,
    /// within the fee it allows.
    pub rate: u64,
    /// The least and the most a coin it locks is worth, in satoshis.
    pub min: u64,
    pub max: u64,
    /// The coin's timeout is this many blocks before the client's lock
    /// expires, at least.
    pub margin: u32,
}

impl Chain {
    /// What a lock pays to have a coin worth `value` sat locked on chain:
    /// the value, the provider's fee and the miners'.
    pub fn pays(&self, value: u64) -> Msat {
        let value = Msat::from_sat(value).unwrap_or(Msat::MAX);
        let miner = Msat::from_sat(self.miner).unwrap_or(Msat::MAX);
        value
            .saturating_add(self.fee.due(value))
            .saturating_add(miner)
    }
}

/// What a provider takes donations on: over LNURL-pay at [`donation_url`]
/// of its public `url`, for the wallet of any Licash code naming a hub it
/// swaps at, paid there in notes less its fee, while its payee is offline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Donations {
    /// Where payers reach it, which may differ from where the wallet does.
    pub url: String,
    /// Its fee on each donation, taken from it.
    pub fee: Fee,
    /// The least and the most donated at once: at most what it holds at
    /// the payee's hub, too.
    #[serde(rename = "min_msat")]
    pub min: Msat,
    #[serde(rename = "max_msat")]
    pub max: Msat,
    /// The domain of the Lightning Addresses of donations it serves
    /// ([`NAMES`]), `host` or `host:port`, if it serves them: unknown to a
    /// provider of an older version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<String>,
    /// What a new name costs ([`NameRequest::payment`]): none if free, as
    /// of a provider of an older version. Said under a name of its own
    /// since a paid name is bound to the code its payer's note proves: a
    /// wallet that does not know the name reads no fee, asks unpaid and is
    /// declined, where it would pay a fee a hub could have its payment
    /// taken for another code with.
    #[serde(
        rename = "bound_name_fee_msat",
        default,
        skip_serializing_if = "is_free"
    )]
    pub name_fee: Msat,
}

fn is_free(fee: &Msat) -> bool {
    fee.is_zero()
}

/// What a provider takes over Lightning for a wallet that asks
/// ([`ReceiveRequest`]): a held invoice of its node, under the wallet's
/// hash, asking the amount and its fee. Once paid, the provider locks the
/// amount to the wallet at the hub under that hash, and settles with the
/// preimage the wallet's claim shows it: unclaimed, its lock is refunded
/// and the payment fails back to its payer. Nothing is taken on trust, but
/// the provider links the receipts of one wallet, paid to one address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receives {
    /// Its fee on the amount, which the invoice asks on top.
    pub fee: Fee,
    /// The least and the most received at once.
    #[serde(rename = "min_msat")]
    pub min: Msat,
    #[serde(rename = "max_msat")]
    pub max: Msat,
}

impl Receives {
    /// What the invoice of a receipt of `amount` asks.
    pub fn asks(&self, amount: Msat) -> Msat {
        amount.saturating_add(self.fee.due(amount))
    }
}

/// The [`Info::features`] of a provider whose receipts' invoices may ask
/// an amount of the wallet's and commit to a description's hash
/// ([`ReceiveRequest::asks`], [`ReceiveRequest::description_hash`]), as
/// LNURL-pay wants.
pub const FEATURE_RECEIVE_EXACT: &str = "receive-exact";

/// The [`Info::features`] of a provider answering [`LIGHTNING_QUOTE`].
pub const FEATURE_LIGHTNING_QUOTE: &str = "lightning-quote";

/// The [`Info::features`] of a provider answering [`RELEASE`].
pub const FEATURE_RELEASE: &str = "release";

/// The [`Info::features`] of a provider taking swaps of point locks
/// ([`Request::tweak`]): [`crate::FEATURE_POINT_LOCKS`], of a hub.
pub const FEATURE_POINT_SWAPS: &str = crate::FEATURE_POINT_LOCKS;

/// The [`Info::features`] of a provider taking a swap of notes paid by
/// several locks at as many hubs ([`Request::parts`]).
pub const FEATURE_PARTS: &str = "parts";

/// The most locks, at as many hubs, that pay one swap: the request's own
/// and its [`Request::parts`].
pub const MAX_PARTS: usize = 8;

/// Ask a provider to give up the client's `lock` at hub `from`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRequest {
    pub from: Address,
    pub lock: Hex,
}

impl ReleaseRequest {
    pub fn new(from: &Address, lock: &ProposalId) -> Self {
        Self {
            from: *from,
            lock: Hex(lock.as_bytes().to_vec()),
        }
    }

    pub fn lock(&self) -> Result<ProposalId, Problem> {
        Ok(ProposalId::from_bytes(self.lock.array("lock")?))
    }
}

/// A provider's release of the notes a lock pays it, as
/// [`licash::release::Release::to_bytes`] writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Released {
    pub release: Hex,
}

impl Released {
    pub fn new(release: &licash::release::Release) -> Self {
        Self {
            release: Hex(release.to_bytes()),
        }
    }

    pub fn decode(&self) -> Result<licash::release::Release, Problem> {
        licash::release::Release::from_bytes(&self.release.0).map_err(Problem::from)
    }
}

/// Ask a provider for an invoice whose payment it pays on as a lock of
/// `amount` to `address` at hub `hub`, under `hash`, the wallet's: the
/// invoice says `memo`, if given, to its payer. The same request again
/// answers the same invoice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiveRequest {
    pub hub: Address,
    pub address: Address,
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    pub hash: Hex,
    /// As [`crate::memo`] makes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    /// What the invoice asks, of a provider naming
    /// [`FEATURE_RECEIVE_EXACT`]: at least `amount` and its fee, the rest
    /// the provider's. Without, it asks exactly those ([`Receives::asks`]).
    #[serde(default, rename = "asks_msat", skip_serializing_if = "Option::is_none")]
    pub asks: Option<Msat>,
    /// The SHA-256 hash of a description given elsewhere, which the
    /// invoice commits to instead of a memo, of a provider naming
    /// [`FEATURE_RECEIVE_EXACT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_hash: Option<Hex>,
}

impl ReceiveRequest {
    pub fn hash(&self) -> Result<[u8; 32], Problem> {
        self.hash.array("hash")
    }

    /// Its description hash, if it commits to one: never with a memo.
    pub fn checked_description_hash(&self) -> Result<Option<[u8; 32]>, Problem> {
        match &self.description_hash {
            None => Ok(None),
            Some(_) if self.memo.is_some() => {
                Err(Problem::invalid("a memo or a description hash, not both"))
            }
            Some(hash) => hash.array("description_hash").map(Some),
        }
    }

    /// What its invoice asks under `terms`: refused if less than the amount
    /// and the fee.
    pub fn asks_under(&self, terms: &Receives) -> Result<Msat, Problem> {
        let least = terms.asks(self.amount);
        match self.asks {
            None => Ok(least),
            Some(asks) if asks >= least => Ok(asks),
            Some(asks) => Err(Problem::invalid(format!(
                "an invoice asking {asks}, less than {least} with the fee"
            ))),
        }
    }

    /// Its memo, if it says one, checked as [`crate::memo`] makes it.
    pub fn checked_memo(&self) -> Result<Option<String>, Problem> {
        match &self.memo {
            None => Ok(None),
            Some(text) => match crate::memo(text)? {
                normal if normal == *text => Ok(Some(normal)),
                _ => Err(Problem::invalid("a memo not as `memo` makes it")),
            },
        }
    }
}

/// What a provider takes on Bitcoin for a wallet that asks
/// ([`DepositRequest`]): a coin paid to a hash-locked output (licash_onchain's
/// `Htlc`) under the wallet's hash, which the provider claims with the
/// preimage and its key, and its payer takes back with the wallet's refund
/// key after the timeout. Once the coin is `depth` deep, the wallet tells
/// the provider of it, and the provider locks the amount to the wallet at
/// the hub under that hash: the wallet's claim of that lock shows the
/// provider the preimage it claims the coin with. Unclaimed, its lock is
/// refunded and the payer takes the coin back once timed out. Nothing is
/// taken on trust, but the provider links the deposits of one wallet, paid
/// to one address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deposits {
    /// Its fee on the amount, which the coin pays on top, rounded up to
    /// the satoshi.
    pub fee: Fee,
    /// What the coin pays on top for the miners of the provider's claim,
    /// in satoshis.
    pub miner: u64,
    /// The least and the most locked to the wallet, in satoshis.
    pub min: u64,
    pub max: u64,
    /// Confirmations the coin needs before the provider locks.
    pub depth: u32,
    /// Blocks from the request within which the coin must confirm.
    pub window: u32,
    /// Blocks from the request to the coin's timeout, at most.
    pub timeout: u32,
}

impl Deposits {
    /// What the coin of a deposit locking `amount` sat pays: the amount,
    /// the provider's fee and its claim's miners.
    pub fn pays(&self, amount: u64) -> u64 {
        amount
            .saturating_add(self.fee.due_sat(amount).unwrap_or(u64::MAX))
            .saturating_add(self.miner)
    }
}

/// Ask a provider for a deposit on Bitcoin, whose coin it pays on as a lock
/// of `amount` sat to `address` at hub `hub`, under `hash`, the wallet's.
/// The coin's payer takes it back with `refund`, an x-only key, after its
/// timeout. Answered with [`crate::Depositing`]: pay exactly its amount to
/// its address, under the provider's key `claim`, by `fund_by`. The same
/// request again answers the same terms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepositRequest {
    pub hub: Address,
    pub address: Address,
    pub amount: u64,
    pub hash: Hex,
    pub refund: Hex,
}

impl DepositRequest {
    pub fn hash(&self) -> Result<[u8; 32], Problem> {
        self.hash.array("hash")
    }

    pub fn refund(&self) -> Result<[u8; 32], Problem> {
        self.refund.array("refund")
    }
}

/// What a provider pays over Lightning: invoices it pays from its own node,
/// for clients' locks at any of its hubs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lightning {
    /// Its node's public key, in hex. It pays an invoice of its own node
    /// too, over a circular route through a channel peer, which takes a
    /// hop more of timelock.
    pub node: String,
    /// Its fee on an invoice's amount, routing fees included, which the
    /// client's lock pays on top.
    pub fee: Fee,
    /// The most an invoice it pays may ask.
    #[serde(rename = "max_msat")]
    pub max: Msat,
    /// The client's lock expires at least this many blocks plus the
    /// invoice's final CLTV delta, and 3, above the tip: its routes'
    /// timelock ends this many blocks before the lock expires. The
    /// provider claims the lock with the preimage before it expires, which
    /// may reach it only on Bitcoin, once a route's last HTLC times out:
    /// these blocks are its time to, its node's and the hub's downtime
    /// included, as a routing node's CLTV delta.
    pub slack: u32,
    /// The nodes whose invoices it pays in notes, no Lightning hop, on
    /// terms of their own: none if empty. A wallet paying such an invoice
    /// through another provider may be declined.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Notes>,
}

/// Invoices of a node a provider pays in notes ([`Lightning::notes`]): of
/// any amount its node asks, for [`Notes::fee`], whatever its channels
/// pay, for a lock expiring [`Notes::blocks`] blocks above the tip, and 3,
/// at least.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notes {
    /// The node's public key, in hex.
    pub node: String,
    /// Its fee on an invoice's amount, to the millisatoshi.
    pub fee: Fee,
    /// The blocks the client's lock outlives the tip by, at least: the
    /// provider pays the invoice's payee by a lock of its own expiring
    /// earlier, which leaves the payee time to claim.
    pub blocks: u32,
    /// The hubs of the payees it pays in notes: a payee at another is paid
    /// over Lightning, or not at all through this provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hubs: Vec<Address>,
}

impl Notes {
    /// What a lock pays to have an invoice of `amount` paid in notes: its
    /// amount and the provider's fee.
    pub fn pays(&self, amount: Msat) -> Msat {
        amount.saturating_add(self.fee.due(amount))
    }
}

impl Lightning {
    /// What a lock pays to have an invoice of `amount` paid: its amount
    /// and the provider's fee.
    pub fn pays(&self, amount: Msat) -> Msat {
        amount.saturating_add(self.fee.due(amount))
    }
}

/// Whether the provider would pay `request`, a BOLT11 invoice, for a lock
/// at hub `from` ([`LIGHTNING_QUOTE`]): nothing is locked or recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightningQuote {
    pub from: Address,
    pub request: String,
}

/// A provider's answer to a [`LightningQuote`]: it would pay the invoice
/// for a lock paying `amount`, its `fee` in it, in notes if `notes`
/// ([`Lightning::notes`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightningQuoted {
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    #[serde(rename = "fee_msat")]
    pub fee: Msat,
    pub notes: bool,
}

/// Swap the client's `lock` at hub `from`, which pays the provider, for a
/// lock of `amount` to `address` at hub `to`. The same request again answers
/// where the swap stands.
///
/// The client's lock is a point lock ([`crate::LockKind::Point`]) and the
/// request names a `tweak` `d`, a nonzero scalar: the provider's lock at `to`
/// is paid by the scalar of `T + d·G`, for `T` the point of the client's
/// lock, so that the hubs see unrelated points. The client claims it with
/// `t + d`, which shows the provider `t` for the client's lock. Only a
/// provider naming [`FEATURE_POINT_SWAPS`] takes it, between hubs naming
/// [`crate::FEATURE_POINT_LOCKS`]. A request without a `tweak`, or for a
/// hash lock, is declined (the field stays optional on the wire, the
/// provider decides).
///
/// A client whose balance is split between hubs pays one swap from
/// several, each lock a part of its payment: the request's own `from`,
/// `lock` and `tweak` are the first part, and `parts` are the others, each
/// at a hub of its own, which the provider claims all or none of: it makes
/// one lock at `to` and, once the client claims it, claims every part with
/// the secret that claim shows. Together the parts pay `amount` and the
/// provider's fee on it, `amount` being what the client receives at `to`.
/// The locks lie under `T` (the first part) and `T + e·G` (the others, `e`
/// the part's `tweak`, nonzero and unlike any other's), so that no two hubs
/// see one point. A provider takes parts only if it names [`FEATURE_PARTS`],
/// and one that does not would take the first alone: a client asks no
/// other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub from: Address,
    pub lock: Hex,
    pub to: Address,
    pub address: Address,
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tweak: Option<Hex>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

/// A lock beside a [`Request`]'s own, at another hub, which pays the
/// provider as a part of the swap. Of a point lock, `tweak` is the scalar
/// `e` its point exceeds the first part's by: `T + e·G`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub from: Address,
    pub lock: Hex,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tweak: Option<Hex>,
}

impl Part {
    pub fn new(from: &Address, lock: &ProposalId) -> Self {
        Self {
            from: *from,
            lock: Hex(lock.as_bytes().to_vec()),
            tweak: None,
        }
    }

    /// This part of a point lock, `tweak` more than the first.
    pub fn tweaked(mut self, tweak: &ScalarBytes) -> Self {
        self.tweak = Some(Hex(tweak.0.to_vec()));
        self
    }

    pub fn lock(&self) -> Result<ProposalId, Problem> {
        Ok(ProposalId::from_bytes(self.lock.array("lock")?))
    }

    /// The tweak of a part of point locks, if it names one: a nonzero
    /// scalar.
    pub fn tweak(&self) -> Result<Option<ScalarBytes>, Problem> {
        scalar(self.tweak.as_ref())
    }
}

fn scalar(tweak: Option<&Hex>) -> Result<Option<ScalarBytes>, Problem> {
    let Some(tweak) = tweak else {
        return Ok(None);
    };
    let tweak = ScalarBytes(tweak.array("tweak")?);
    tweak
        .to_nonzero()
        .map_err(|_| Problem::invalid("tweak must be a nonzero scalar"))?;
    Ok(Some(tweak))
}

impl Request {
    pub fn new(
        from: &Address,
        lock: &ProposalId,
        to: &Address,
        address: &Address,
        amount: Msat,
    ) -> Self {
        Self {
            from: *from,
            lock: Hex(lock.as_bytes().to_vec()),
            to: *to,
            address: *address,
            amount,
            tweak: None,
            parts: Vec::new(),
        }
    }

    /// This request paid also by `part`, a lock at another hub.
    pub fn with_part(mut self, part: Part) -> Self {
        self.parts.push(part);
        self
    }

    /// This request for a point lock, tweaked by `tweak`.
    pub fn tweaked(mut self, tweak: &ScalarBytes) -> Self {
        self.tweak = Some(Hex(tweak.0.to_vec()));
        self
    }

    pub fn lock(&self) -> Result<ProposalId, Problem> {
        Ok(ProposalId::from_bytes(self.lock.array("lock")?))
    }

    /// The tweak of a point lock's swap, if it names one: a nonzero scalar.
    pub fn tweak(&self) -> Result<Option<ScalarBytes>, Problem> {
        scalar(self.tweak.as_ref())
    }

    /// Every part paying the swap, the request's own lock first: at most
    /// [`MAX_PARTS`], each with a lock of 32 bytes and a tweak if it names
    /// one, a nonzero scalar.
    pub fn all_parts(&self) -> Result<Vec<Part>, Problem> {
        let first = Part {
            from: self.from,
            lock: self.lock.clone(),
            tweak: self.tweak.clone(),
        };
        all_of(first, &self.parts)
    }
}

/// `first` and the `rest` beside it, each checked as [`Request::all_parts`]
/// says.
fn all_of(first: Part, rest: &[Part]) -> Result<Vec<Part>, Problem> {
    if rest.len() >= MAX_PARTS {
        return Err(Problem::invalid(format!(
            "a swap is paid by {MAX_PARTS} locks at most"
        )));
    }
    let all: Vec<Part> = std::iter::once(first).chain(rest.iter().cloned()).collect();
    for part in &all {
        part.lock()?;
        part.tweak()?;
    }
    Ok(all)
}

/// Where a swap stands, by the client's lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swap {
    /// The client's lock at `from`.
    pub id: Hex,
    pub state: State,
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    /// The provider's lock at `to`, once made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<Hex>,
    /// Its expiry.
    pub expiry: u32,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Swap {
    /// The provider's lock, decoded.
    pub fn lock(&self) -> Result<Option<ProposalId>, Problem> {
        self.lock
            .as_ref()
            .map(|l| Ok(ProposalId::from_bytes(l.array("lock")?)))
            .transpose()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Taken: the provider is locking at `to`.
    Accepted,
    /// The provider's lock is certified: the client claims it.
    Locked,
    /// The client claimed it: the provider claims the client's lock.
    Paid,
    /// Both locks paid.
    Done,
    /// The client never claimed: the provider's lock is refunded, and the
    /// client's will be once expired.
    Refunded,
    /// The provider did not lock: the client's lock is refunded once
    /// expired.
    Failed,
    /// A state of a later version of the protocol: read as the swap under
    /// way, nothing of it final.
    #[serde(other)]
    Unknown,
}

/// Pay the client's `lock` at hub `from`, which pays the provider, out on
/// Bitcoin: lock a coin worth `value` under the lock's hash, claimed with
/// the client's key `claim`, x-only. The same request again answers where
/// the payout stands. For a claim paying a silent payment address, `scan`,
/// its scan key blinded (33 bytes), which the provider answers its
/// [`Share`] of.
///
/// As a swap of notes ([`Request::parts`]), a payout may be paid by several
/// locks, `from` and `lock` the first and `parts` the others, each at a hub
/// of its own and under the one hash, with no tweak: together they pay
/// `value` and the provider's fees on it. The provider funds one coin and,
/// once the client's claim of it shows the preimage, claims every part with
/// it. A provider takes parts only if it names [`FEATURE_PARTS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainRequest {
    pub from: Address,
    pub lock: Hex,
    pub claim: Hex,
    pub value: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<Hex>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

/// The provider's share of a client's blinded scan key `B'`: `x_r B'`,
/// `x_r` the secret of its refund key (that of even y), with a proof of it,
/// `(e, s)` (see `licash_onchain::silent_claim::Share`), each 32 bytes but
/// the point's 33.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub point: Hex,
    pub e: Hex,
    pub s: Hex,
}

impl ChainRequest {
    pub fn new(from: &Address, lock: &ProposalId, claim: [u8; 32], value: u64) -> Self {
        Self {
            from: *from,
            lock: Hex(lock.as_bytes().to_vec()),
            claim: Hex(claim.to_vec()),
            value,
            scan: None,
            parts: Vec::new(),
        }
    }

    /// This request paid also by `part`, a lock at another hub.
    pub fn with_part(mut self, part: Part) -> Self {
        self.parts.push(part);
        self
    }

    /// Every part paying the payout, the request's own lock first, as
    /// [`Request::all_parts`] checks them.
    pub fn all_parts(&self) -> Result<Vec<Part>, Problem> {
        let first = Part {
            from: self.from,
            lock: self.lock.clone(),
            tweak: None,
        };
        all_of(first, &self.parts)
    }

    /// Asking the provider's share of `scan`, a blinded scan key.
    pub fn with_scan(mut self, scan: [u8; 33]) -> Self {
        self.scan = Some(Hex(scan.to_vec()));
        self
    }

    pub fn scan(&self) -> Result<Option<[u8; 33]>, Problem> {
        self.scan.as_ref().map(|s| s.array("scan")).transpose()
    }

    pub fn lock(&self) -> Result<ProposalId, Problem> {
        Ok(ProposalId::from_bytes(self.lock.array("lock")?))
    }

    pub fn claim(&self) -> Result<[u8; 32], Problem> {
        self.claim.array("claim")
    }
}

/// Where a payout stands, by the client's lock: `Accepted` while its coin
/// is not confirmed, `Locked` once it is, `Paid` once the client claimed
/// it, `Done` once the provider claimed the client's lock, `Refunded` once
/// the provider took the coin back, `Failed` if it never locked one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainSwap {
    /// The client's lock at `from`.
    pub id: Hex,
    pub state: State,
    pub value: u64,
    /// The provider's key, x-only, that takes the coin back after block
    /// `timeout`.
    pub refund: Hex,
    /// A block height, before the client's lock expires: never a time.
    pub timeout: u32,
    /// The coin, once confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub funding: Option<Funding>,
    /// The coin's transaction once broadcast, confirmed or not: for the
    /// client to show it before `funding` says where it is. Providers
    /// before it say nothing of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub txid: Option<String>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Its share of the request's `scan`, if it asked one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<Share>,
}

impl ChainSwap {
    /// The provider's refund key, decoded.
    pub fn refund(&self) -> Result<[u8; 32], Problem> {
        self.refund.array("refund")
    }
}

/// Pay `request`, a BOLT11 invoice, for the client's `lock` at hub `from`,
/// which pays the provider the invoice's amount and its fee on the preimage
/// of the invoice's hash. The same request again answers where the payment
/// stands.
///
/// As a swap of notes ([`Request::parts`]), an invoice may be paid by
/// several locks, `from` and `lock` the first and `parts` the others, each
/// at a hub of its own and under the invoice's hash, with no tweak:
/// together they pay the invoice and the provider's fee on it. The provider
/// makes one payment and, once it shows the preimage, claims every part
/// with it. A provider takes parts only if it names [`FEATURE_PARTS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightningRequest {
    pub from: Address,
    pub lock: Hex,
    pub request: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

impl LightningRequest {
    pub fn new(from: &Address, lock: &ProposalId, request: &str) -> Self {
        Self {
            from: *from,
            lock: Hex(lock.as_bytes().to_vec()),
            request: request.to_owned(),
            parts: Vec::new(),
        }
    }

    /// This request paid also by `part`, a lock at another hub.
    pub fn with_part(mut self, part: Part) -> Self {
        self.parts.push(part);
        self
    }

    /// Every part paying the invoice, the request's own lock first, as
    /// [`Request::all_parts`] checks them.
    pub fn all_parts(&self) -> Result<Vec<Part>, Problem> {
        let first = Part {
            from: self.from,
            lock: self.lock.clone(),
            tweak: None,
        };
        all_of(first, &self.parts)
    }

    pub fn lock(&self) -> Result<ProposalId, Problem> {
        Ok(ProposalId::from_bytes(self.lock.array("lock")?))
    }
}

/// Where an invoice payment stands, by the client's lock: `Accepted` while
/// the provider pays it, `Paid` once paid, `Done` once the provider claimed
/// the client's lock, `Failed` if it was not paid: the client's lock is
/// refunded once expired.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightningSwap {
    /// The client's lock at `from`.
    pub id: Hex,
    pub state: State,
    /// The invoice's amount.
    #[serde(rename = "amount_msat")]
    pub amount: Msat,
    /// The preimage the payment bought, once paid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preimage: Option<Hex>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl LightningSwap {
    /// The preimage, decoded.
    pub fn preimage(&self) -> Result<Option<[u8; 32]>, Problem> {
        self.preimage
            .as_ref()
            .map(|p| p.array("preimage"))
            .transpose()
    }
}
