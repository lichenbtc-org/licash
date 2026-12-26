//! Contracts forced closed when their hub went silent: the notes at the
//! hub, up to the contract's cap, claimed on Bitcoin, paid back on Bitcoin
//! once the hub's window to answer passed. Started only by the holder's
//! explicit choice, carried on with the other contracts as the chain
//! moves. A hub that answers instead says what the claim is owed and must
//! prove it on Bitcoin: the wallet checks the hub's proof, challenges one
//! that does not verify, and is paid what the outcome says. The phone
//! proves nothing.

#[cfg(feature = "native")]
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};

use bitcoin::{BlockHash, FeeRate};
use licash_contracts::holder;
use licash_contracts::holder::recovery::{self, Stage};
use licash_wallet::Transport;

#[cfg(feature = "native")]
use super::{deep, Wallet};
use crate::LicashError;
#[cfg(feature = "native")]
use crate::{chain::Chain, ChainSource};

/// The least rate of its fees, in sat/vB, and its rate without one of the
/// chain's. Her publication P starts at it, then is made again to pay more
/// as its window runs out, whatever the chain says; her challenge's fee
/// child is made again at the rate its deadline gives. The timeout's fee
/// coin, sized at twice it, is never bumped.
const RECOVERY_RATE: u64 = 2;

/// The last rate read, of the best chain's block of this hash.
static RATE: Mutex<Option<(BlockHash, FeeRate)>> = Mutex::new(None);

/// Its fees' rate: what the chain's last blocks paid, as the light client
/// reads them (no peer estimates), [`RECOVERY_RATE`] at least. Its blocks
/// are fetched whole: asked for only while a close is under way, once a
/// block.
pub async fn rate<C: holder::Chain>(chain: &C) -> FeeRate {
    let floor = FeeRate::from_sat_per_vb(RECOVERY_RATE).expect("a rate");
    let tip = match chain.height().await {
        Ok(height) => chain.hash(height).await,
        Err(e) => Err(e),
    };
    let tip = match tip {
        Ok(tip) => tip,
        Err(e) => {
            tracing::warn!("no fee rate of the chain's blocks: {e}");
            return floor;
        }
    };
    let cached = *RATE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, rate)) = cached.filter(|(hash, _)| *hash == tip) {
        return rate;
    }
    let rate = match chain.fee_rate(6).await {
        Ok(Some(rate)) => rate.max(floor),
        Ok(None) => floor,
        Err(e) => {
            tracing::warn!("no fee rate of the chain's blocks: {e}");
            return floor;
        }
    };
    *RATE.lock().unwrap_or_else(PoisonError::into_inner) = Some((tip, rate));
    rate
}

/// A contract being forced closed, as the wallet last saw it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct Recovery {
    /// The contract's id, in hex.
    pub id: String,
    pub stage: RecoveryStage,
    /// Past giving it up: the notes it claimed are gone from the balance
    /// for good, to come back on Bitcoin.
    pub irrevocable: bool,
    /// What the notes it claimed come to, in sat, and how many they are.
    pub claimed: u64,
    pub notes: u32,
    /// Its request on Bitcoin and the transaction publishing its claim,
    /// once signed, their ids in hex.
    pub request: Option<String>,
    pub publication: Option<String>,
    /// The transaction paying the claim back once the hub let its window
    /// pass, and the one sweeping it to the wallet, once built.
    pub timeout: Option<String>,
    pub sweep: Option<String>,
    /// The block its next step waits for, if it waits for one.
    pub next_at: Option<u32>,
    /// What stopped its last step, if anything did.
    pub error: Option<String>,
    /// The hub's answer to its request, its id in hex, and the last block
    /// the hub's proof may be posted in, once known.
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub response: Option<String>,
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub deadline: Option<u32>,
    /// Whether the hub's proof, once posted, verifies.
    #[cfg_attr(feature = "native", uniffi(default = false))]
    pub proved: bool,
    /// The hub's proof posted, and the payout after it, their ids in hex.
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub assertion: Option<String>,
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub payout: Option<String>,
    /// What the hub says the claim is owed, distinct from the claim and
    /// from what was received.
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub corrected: Option<u64>,
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub received: Option<u64>,
    /// The last fold of a close on her claim the hub signed, its id in
    /// hex, once it did ([`RecoveryStage::Folding`]).
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub fold: Option<String>,
    /// Its claim held out of blocks by the fee her contract's reserve
    /// pays: on once she allows more ([`Wallet::allow_publication_fee`]).
    #[cfg_attr(feature = "native", uniffi(default = false))]
    pub fee_capped: bool,
    /// While its claim is put on Bitcoin and in no block, the last block
    /// (inclusive) the transaction it waits on is safe in, before the hub
    /// may act ([`recovery::Recovery::publish_by`]): the apps compute the
    /// blocks left as this less the tip, none or less meaning the safe
    /// window has passed. None where it does not apply or is not read.
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub publish_by: Option<u32>,
    /// What a forced close just made says of its time, none for one listed
    /// ([`force_close`]): the last block its request may confirm in, the
    /// blocks left to it, the last block of the margin it is planned
    /// within (none if that never fits), and whether the chain is past
    /// that margin, so that the request may not confirm in time. A
    /// warning: the deadline alone gates a forced close.
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub request_deadline: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub request_blocks_left: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub safe_margin_ends: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = false))]
    pub past_safe_margin: bool,
    /// Its steps, in order, along the path it takes: a timeline, the
    /// apps' words for each theirs.
    #[cfg_attr(feature = "native", uniffi(default = []))]
    #[serde(default)]
    pub steps: Vec<RecoveryStep>,
    /// Her reserve in its contract, in sat, as its stored quote has it
    /// (`Contract::reserve`): 0 where it holds none of hers and her own
    /// coins on Bitcoin pay its fees. None where this build cannot read it:
    /// not guessed.
    #[serde(default)]
    #[cfg_attr(feature = "native", uniffi(default = None))]
    pub reserve: Option<u64>,
}

/// One step of a recovery's timeline.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct RecoveryStep {
    pub kind: RecoveryStepKind,
    pub mark: StepMark,
    /// Its transaction's id in hex, once known.
    pub txid: Option<String>,
    /// The block its transaction is in, once it is.
    pub height: Option<u32>,
    /// For a step not done, the block it is expected by, or must be by.
    pub by: Option<u32>,
    /// In sat: the claim, what the hub says it is owed, or what she
    /// received, as the kind says.
    pub amount: Option<u64>,
}

/// What a step of a recovery is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStepKind {
    /// Her notes taken out of her balance, off chain.
    Claimed,
    /// Her request on Bitcoin.
    Request,
    /// Her claim filed on Bitcoin.
    Publication,
    /// The hub's window to answer, running.
    AnswerWindow,
    /// The hub's answer: the amount is what it says her claim is owed.
    Answer,
    /// Her contest of the answer.
    Contest,
    /// The hub's proof.
    Proof,
    /// The hub's proof, which does not verify.
    BadProof,
    /// Her challenge of a proof that does not verify.
    Challenge,
    /// A timeout paying her claim.
    Payback,
    /// The payout after a proof, or an answer she let stand.
    Payout,
    /// Her sweep to the wallet: the amount is what she received.
    Sweep,
    /// The cooperative close paying her claim.
    Fold,
    /// The contract's collateral went elsewhere.
    Lost,
}

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum StepMark {
    /// It happened.
    Done,
    /// What the recovery is on: one, while it is not over.
    Now,
    /// To come.
    Next,
}

fn step(s: &recovery::Step) -> RecoveryStep {
    use recovery::StepKind as K;
    RecoveryStep {
        kind: match s.kind {
            K::Claimed => RecoveryStepKind::Claimed,
            K::Request => RecoveryStepKind::Request,
            K::Publication => RecoveryStepKind::Publication,
            K::AnswerWindow => RecoveryStepKind::AnswerWindow,
            K::Answer => RecoveryStepKind::Answer,
            K::Contest => RecoveryStepKind::Contest,
            K::Proof => RecoveryStepKind::Proof,
            K::BadProof => RecoveryStepKind::BadProof,
            K::Challenge => RecoveryStepKind::Challenge,
            K::Payback => RecoveryStepKind::Payback,
            K::Payout => RecoveryStepKind::Payout,
            K::Sweep => RecoveryStepKind::Sweep,
            K::Fold => RecoveryStepKind::Fold,
            K::Lost => RecoveryStepKind::Lost,
        },
        mark: match s.mark {
            recovery::Mark::Done => StepMark::Done,
            recovery::Mark::Now => StepMark::Now,
            recovery::Mark::Next => StepMark::Next,
        },
        txid: s.txid.map(|t| t.to_string()),
        height: s.height,
        by: s.by,
        amount: s.amount,
    }
}

/// Where a forced close, or a close on a fold of her claim, stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStage {
    /// Closed with the hub, cooperatively: her claim's notes are out of her
    /// balance, and its fold, which pays them and her reserve on Bitcoin,
    /// awaited. The claim is filed on Bitcoin by a forced close, by itself
    /// should the fold be late; any fold signed may still confirm.
    Folding,
    /// The notes claimed: it may still be given up, until its request may
    /// be in the next block.
    Claimed,
    /// Its request signed, on its way into a block.
    Requesting,
    /// Its request in a block: the hub's window to answer running.
    Requested,
    /// The window passed unanswered: the payback on its way, then its
    /// delay running.
    TimingOut,
    /// The payback swept to the wallet, until in a block.
    Sweeping,
    /// Its value back in the wallet on Bitcoin.
    Done,
    /// The hub answered that the claim is owed less: the wallet checks its
    /// evidence and lets the answer stand, or contests it, and its proof is
    /// awaited.
    Answered,
    /// The contract's collateral went elsewhere.
    Lost,
    /// The hub's proof in a block: checked, then the payout on its way.
    Asserted,
    /// The hub's proof did not verify: the wallet's challenge on its way.
    Challenging,
    /// The challenge in a block: the hub's chance to answer it running,
    /// then the payout on its way.
    Challenged,
    /// The payout after the proof in a block: its delay running.
    Paid,
}

pub fn stage(s: Stage) -> RecoveryStage {
    match s {
        Stage::Claiming | Stage::Claimed | Stage::GivingUp => RecoveryStage::Claimed,
        Stage::Irrevocable | Stage::Signing | Stage::Published => RecoveryStage::Requesting,
        Stage::Requested => RecoveryStage::Requested,
        Stage::TimingOut | Stage::TimedOut => RecoveryStage::TimingOut,
        Stage::Sweeping => RecoveryStage::Sweeping,
        Stage::Done => RecoveryStage::Done,
        Stage::Answered | Stage::Contesting | Stage::Contested => RecoveryStage::Answered,
        Stage::Asserted | Stage::Succeeding => RecoveryStage::Asserted,
        Stage::Challenging => RecoveryStage::Challenging,
        Stage::Challenged => RecoveryStage::Challenged,
        Stage::Paid => RecoveryStage::Paid,
        Stage::Lost => RecoveryStage::Lost,
        Stage::Folding => RecoveryStage::Folding,
    }
}

/// Her reserve in each contract of the wallet `path`, by id (none of one
/// this build cannot read), for a recovery or an exit to say what pays its
/// fees. Read once per contract ([`holder::reserves`]).
pub(super) fn reserves_in(path: &std::path::Path) -> std::collections::HashMap<[u8; 32], u64> {
    holder::list(path)
        .and_then(|all| holder::reserves(path, &all))
        .unwrap_or_else(|e| {
            tracing::warn!("no reserves of contracts to tell: {e:#}");
            Default::default()
        })
}

/// `r` as the apps see it, `reserve` hers in its contract ([`Recovery::reserve`]).
pub fn shown(r: &recovery::Recovery, reserve: Option<u64>) -> Recovery {
    let txid = |t: Option<bitcoin::Txid>| t.map(|t| t.to_string());
    Recovery {
        id: hex::encode(r.id),
        stage: stage(r.stage),
        irrevocable: r.irrevocable,
        claimed: r.claimed,
        notes: u32::try_from(r.notes).unwrap_or(u32::MAX),
        request: txid(r.request),
        publication: txid(r.publication),
        timeout: txid(r.timeout),
        sweep: txid(r.sweep),
        next_at: r.next_at,
        error: r.error.clone(),
        response: txid(r.response),
        deadline: r.deadline,
        proved: r.proved,
        assertion: txid(r.assertion),
        payout: txid(r.payout),
        corrected: r.corrected,
        received: r.received,
        fold: txid(r.fold),
        fee_capped: r.fee_capped,
        publish_by: r.publish_by,
        request_deadline: None,
        request_blocks_left: None,
        safe_margin_ends: None,
        past_safe_margin: false,
        steps: r.steps.iter().map(step).collect(),
        reserve,
    }
}

pub fn contract_id(id: &str) -> Result<[u8; 32], LicashError> {
    let mut out = [0; 32];
    hex::decode_to_slice(id.trim(), &mut out)
        .map_err(|_| LicashError::invalid(format!("{id} is no contract id")))?;
    Ok(out)
}

fn failed(e: anyhow::Error) -> LicashError {
    LicashError::from_any(e, |reason| LicashError::Failed { reason })
}

/// What a forced close tries of a dispute, on a test network only (the
/// app's advanced mode): none of it in a forced close of a hub gone
/// silent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct DisputeTrial {
    /// Ask the hub to dispute her claim though it is owed whole: a hub
    /// built for tests of disputes responds that it is owed nothing, she
    /// contests, and her contest's timeout pays her claim and its reserve.
    pub dispute: bool,
    /// Claim, besides her notes, notes she already spent: the hub responds
    /// with their spends, and her claim is paid what is left.
    pub overclaim: bool,
    /// Contest the hub's response even where its evidence bears it out,
    /// for the hub to prove it.
    pub contest_anyway: bool,
}

impl From<DisputeTrial> for recovery::Trial {
    fn from(t: DisputeTrial) -> Self {
        Self {
            dispute: t.dispute,
            overclaim: t.overclaim,
            contest_anyway: t.contest_anyway,
        }
    }
}

/// How a fee her wallet pays at most stands against the rates the chain
/// asks now, as the explorer recommends them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum FeeCheck {
    /// The explorer not asked, or not answering: nothing known.
    Unchecked,
    /// At its rate for the next hour at least.
    Enough,
    /// Below its rate for the next hour: in, but slowly, if at all soon.
    Tight,
    /// Below the least it relays: not in at all at these rates.
    Insufficient,
}

/// The fees of a forced close, checked before it: the rates, in sat/vB.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ForceCloseFees {
    /// The explorer's least rate and its rate for the next hour, if read.
    pub minimum_rate: Option<f64>,
    pub hour_rate: Option<f64>,
    /// The most her publication pays of her reserve in the contract, her
    /// coins on Bitcoin adding to it; in a contract with no reserve of hers
    /// (`Recovery::reserve` 0), the rate her own coins pay it at, which no
    /// reserve caps.
    pub publication_rate: f64,
    pub publication: FeeCheck,
    /// The most a challenge and its fee child pay together, of her largest
    /// coin, should the hub prove falsely.
    pub challenge_rate: f64,
    pub challenge: FeeCheck,
    /// The least, in sat, a coin of hers besides her others should hold
    /// for a challenge's fee, at the rate of the chain's last blocks, if
    /// she holds none: without it, a challenge pays what her coins hold.
    pub challenge_shortfall: Option<u64>,
}

impl ForceCloseFees {
    /// Of the explorer's `rates` (least, next hour), if read, and what
    /// her publication and challenge pay at most.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    fn of(
        rates: Option<(f64, f64)>,
        publication_rate: f64,
        challenge_rate: f64,
        challenge_shortfall: Option<u64>,
    ) -> Self {
        let check = |pays: f64| match rates {
            None => FeeCheck::Unchecked,
            Some((least, _)) if pays < least => FeeCheck::Insufficient,
            Some((_, hour)) if pays < hour => FeeCheck::Tight,
            Some(_) => FeeCheck::Enough,
        };
        Self {
            minimum_rate: rates.map(|(least, _)| least),
            hour_rate: rates.map(|(_, hour)| hour),
            publication_rate,
            publication: check(publication_rate),
            challenge_rate,
            challenge: check(challenge_rate),
            challenge_shortfall,
        }
    }
}

/// How long the explorer is waited on: a check, not what a close waits for.
#[cfg(feature = "native")]
const EXPLORER_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The rates the explorer at `base` recommends, its least and its next
/// hour's, through `wallet`'s transport: none if it does not answer them.
#[cfg(feature = "native")]
async fn recommended<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    base: &str,
) -> Option<(f64, f64)> {
    let url = format!("{}/api/v1/fees/recommended", base.trim_end_matches('/'));
    let asked = wallet.transport().request(&url, None);
    let answer = match tokio::time::timeout(EXPLORER_WAIT, asked).await {
        Ok(Ok(answer)) if answer.status == 200 => answer,
        Ok(Ok(answer)) => {
            tracing::info!(url, status = answer.status, "no fee rates of the explorer");
            return None;
        }
        Ok(Err(e)) => {
            tracing::info!(url, "no fee rates of the explorer: {e}");
            return None;
        }
        Err(_) => {
            tracing::info!(url, "no fee rates of the explorer in time");
            return None;
        }
    };
    rates_of(&answer.body)
}

/// The least rate and the next hour's of a mempool explorer's answer to
/// `/api/v1/fees/recommended`, if it reads as rates.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn rates_of(body: &[u8]) -> Option<(f64, f64)> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Recommended {
        minimum_fee: f64,
        hour_fee: f64,
    }
    let r: Recommended = serde_json::from_slice(body).ok()?;
    let rate = |r: f64| (r.is_finite() && r > 0.0).then_some(r);
    let least = rate(r.minimum_fee)?;
    Some((least, rate(r.hour_fee)?.max(least)))
}

/// The fees of forcing contract `id` (in hex) closed, checked before she
/// does: its publication's, of her reserve in it, and a challenge's, of her
/// largest coin on Bitcoin, against the `rates` (least, next hour's) an
/// explorer recommends now, if it was asked. A warning, never a refusal.
/// `tip` is the chain's height as last seen. Over the SDK's wallet on any
/// transport, for the browser's to share.
pub async fn force_close_fees<T: Transport, C: holder::Chain>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &C,
    tip: u32,
    id: &str,
    rates: Option<(f64, f64)>,
) -> Result<ForceCloseFees, LicashError> {
    let id = contract_id(id)?;
    let file = wallet.path();
    let inspected = holder::inspect(wallet, file, &id, tip).map_err(failed)?;
    let bound = bitcoin::Amount::from_sat(u64::from(inspected.claim_limit) + inspected.hub_reserve);
    let rate = rate(chain).await;
    let suite = inspected.suite;
    let shortfall = recovery::challenge_shortfall(wallet, file, suite, rate, Some(bound))
        .map_err(failed)?
        .map(|a| a.to_sat());
    let coins = holder::coins(wallet, file).map_err(failed)?;
    let largest = bitcoin::Amount::from_sat(coins.first().map_or(0, |c| c.value));
    Ok(ForceCloseFees::of(
        rates,
        publication_rate(inspected.holder_reserve, inspected.forced_close_rate, rate),
        recovery::challenge_rate(suite, largest, Some(bound)),
        shortfall,
    ))
}

/// The rate her publication pays at most, sat/vB: what her reserve affords
/// where she has one, else the `rate` of the chain's last blocks, which her
/// own coins pay it at whole (no reserve to cap it, a commitment's coins the
/// limit instead, and an allowance beyond them).
fn publication_rate(reserve: u64, afforded: f64, rate: FeeRate) -> f64 {
    match reserve {
        0 => rate.to_sat_per_kwu() as f64 / 250.0,
        _ => afforded,
    }
}

/// What pays a forced close's fees out of her notes: for the browser's
/// wallet and the native one each to find a provider their own way.
pub trait Pays {
    /// `amount` sat paid out of her notes to `to`, its payout's hash told
    /// `record` before it is made: the payout's hash.
    fn pay(
        &self,
        to: &str,
        amount: u64,
        record: &dyn Fn(&str) -> Result<(), LicashError>,
    ) -> impl std::future::Future<Output = Result<String, LicashError>>;
}

/// The least a payout for a forced close's fees asks: swap providers pay
/// out no smaller coin by default (`licash-swaps --payout-min`), and what
/// it holds beyond the fees comes back to her as change.
const FEE_PAYOUT_FLOOR: u64 = 10_000;

/// Pay out of her notes, to her own silent payment address, each coin her
/// forced closes need of hers on Bitcoin to pay their fees
/// ([`recovery::fee_needs`]), as `payer` does: each recorded as awaited
/// before it is made, else not made. One not paid out is left to her coins,
/// as are its fees; nothing else held up. Over the SDK's wallet on any
/// transport, for the browser's to share.
pub async fn fund_recoveries<T: Transport, C: holder::Chain>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &C,
    payer: &impl Pays,
) {
    let active =
        recovery::recoveries(wallet.path()).is_ok_and(|all| all.iter().any(|r| !r.stage.over()));
    if !active {
        return;
    }
    let rate = rate(chain).await;
    let needs = match recovery::fee_needs(wallet, chain, wallet.path(), rate).await {
        Ok(needs) => needs,
        Err(e) => {
            tracing::warn!("forced closes' fees not looked at: {e:#}");
            return;
        }
    };
    let to = wallet.silent_keys().address().to_string();
    for need in needs {
        let amount = need.amount.to_sat().max(FEE_PAYOUT_FLOOR);
        // Each payout recorded as awaited before it is made: one made is
        // never asked for again.
        let record = |hash: &str| {
            recovery::expect_fee(wallet.path(), &need.id, need.purpose, hash).map_err(|e| {
                LicashError::Unavailable {
                    reason: format!("a fee payout not recorded: {e:#}"),
                }
            })
        };
        let id = hex::encode(need.id);
        match payer.pay(&to, amount, &record).await {
            Ok(hash) => {
                tracing::info!(%id, %hash, amount, "notes paid out for a forced close's fees");
            }
            Err(e) => tracing::warn!(%id, amount, "no payout for a forced close's fees: {e}"),
        }
    }
}

/// Contract `id` (in hex) forced closed through `chain`, its hub silent,
/// carried on as far as the chain lets it, trying `trial`, if anything:
/// over the SDK's wallet on any transport, for the browser's to share.
pub async fn force_close<T: Transport, C: holder::Chain>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &C,
    id: &str,
    trial: DisputeTrial,
) -> Result<Recovery, LicashError> {
    let id = contract_id(id)?;
    recovery::confirm_unused(wallet.path(), &id).map_err(failed)?;
    let rate = rate(chain).await;
    let forced = recovery::force_close_with(wallet, chain, wallet.path(), &id, rate, trial.into())
        .await
        .map_err(failed)?;
    tracing::warn!(id = %hex::encode(id), stage = forced.stage.as_str(), "contract forced closed");
    // Told after it is done, and only if it can be: a warning, no refusal.
    let exit_margin = super::exits::consent(wallet.path())
        .ok()
        .flatten()
        .map_or(super::exits::DEFAULT_EXIT_MARGIN, |c| c.exit_margin);
    let margin = recovery::request_margin(wallet, chain, wallet.path(), &id, exit_margin)
        .await
        .map_err(|e| tracing::warn!("no request deadline to tell: {e:#}"))
        .ok();
    let reserve = reserves_in(wallet.path()).get(&id).copied();
    Ok(shown_with(&forced, margin, reserve))
}

/// `shown`, with the time its request has, if told ([`force_close`]).
fn shown_with(
    r: &recovery::Recovery,
    margin: Option<holder::safety::RequestMargin>,
    reserve: Option<u64>,
) -> Recovery {
    let mut shown = shown(r, reserve);
    if let Some(margin) = margin {
        shown.request_deadline = Some(margin.deadline);
        shown.request_blocks_left = Some(margin.left);
        shown.safe_margin_ends = margin.safe_by;
        shown.past_safe_margin = margin.past;
    }
    shown
}

/// What closing a contract early would pay her and cost, as her wallet
/// alone works it out ([`close_preview`]).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct ClosePreview {
    /// What its fold pays her of her notes, in sat.
    pub claimed: u64,
    /// Her reserve, which it pays back too, in sat, if read.
    pub reserve: Option<u64>,
    /// How many notes it claims.
    pub notes: u32,
    /// The hub's fee for gathering her notes into one of exactly the claim
    /// first, in msat, if that is done.
    pub consolidation_fee_msat: Option<u64>,
    /// What stays hers at the hub after, in msat.
    pub kept_msat: u64,
    /// The close was signed before and is asked again as it was: what it
    /// pays no longer changes.
    pub pinned: bool,
}

/// What closing contract `id` (in hex) early would pay and cost her, read
/// at chain height `tip` from her wallet alone: nothing is sent.
pub fn close_preview<T: Transport>(
    wallet: &licash_wallet::Wallet<T>,
    tip: u32,
    id: &str,
) -> Result<ClosePreview, LicashError> {
    let id = contract_id(id)?;
    let shown = holder::close_preview(wallet, wallet.path(), &id, tip).map_err(failed)?;
    Ok(ClosePreview {
        claimed: shown.claim,
        reserve: shown.reserve,
        notes: u32::try_from(shown.notes).unwrap_or(u32::MAX),
        consolidation_fee_msat: shown.consolidation_fee_msat,
        kept_msat: shown.kept_msat,
        pinned: shown.pinned,
    })
}

/// Contract `id` (in hex) closed early with its hub, cooperatively, through
/// `chain`: the fold's txid. Over the SDK's wallet on any transport. A
/// contract restored from a backup is held until she confirms the backup
/// is the only copy in use: `confirm_unused` does, as a forced close does.
/// With `at_least`, a close that would now claim fewer sat of her notes
/// than that (what [`close_preview`] showed her) is refused before anything
/// is spent ([`holder::CLAIM_CHANGED`]); a close signed before is asked
/// again as it was.
pub async fn close<T: Transport, C: holder::Chain>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &C,
    id: &str,
    confirm_unused: bool,
    at_least: Option<u64>,
) -> Result<String, LicashError> {
    let id = contract_id(id)?;
    if confirm_unused {
        recovery::confirm_unused(wallet.path(), &id).map_err(failed)?;
    }
    let least = at_least.unwrap_or(0);
    let txid = holder::close_at_least(wallet, chain, wallet.path(), &id, least)
        .await
        .map_err(failed)?;
    tracing::info!(id = %hex::encode(id), %txid, "contract closed early");
    Ok(txid.to_string())
}

/// The contracts forced closed, the oldest first, as last seen in the file
/// of the wallet `path`.
pub fn recoveries(path: &std::path::Path) -> Result<Vec<Recovery>, LicashError> {
    let all = recovery::recoveries(path).map_err(failed)?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let reserves = reserves_in(path);
    Ok(all
        .iter()
        .map(|r| shown(r, reserves.get(&r.id).copied()))
        .collect())
}

/// Every forced close carried on as far as `chain` lets it. One that cannot
/// go on is an error, which holds up nothing else.
pub async fn advance<T: Transport, C: holder::Chain>(
    wallet: &licash_wallet::Wallet<T>,
    chain: &C,
) -> anyhow::Result<()> {
    let active =
        recovery::recoveries(wallet.path()).is_ok_and(|all| all.iter().any(|r| !r.stage.over()));
    if !active {
        return Ok(());
    }
    let rate = rate(chain).await;
    recovery::advance(wallet, chain, wallet.path(), rate)
        .await
        .map(drop)
}

/// Forced closes.
#[cfg(feature = "native")]
#[uniffi::export]
impl Wallet {
    /// Force contract `id` (in hex) closed, its hub silent: the notes at
    /// its hub, up to its cap, leave the balance and are claimed on
    /// Bitcoin through `chain`, carried on as far as the chain lets it.
    /// Irrevocable once its request may be in the next block. Refused for
    /// a contract not protecting yet, or any longer. Trying `trial`, if
    /// anything: refused on Bitcoin's network.
    pub fn force_close_contract(
        &self,
        chain: Arc<dyn ChainSource>,
        id: String,
        trial: DisputeTrial,
    ) -> Result<Recovery, LicashError> {
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let chain = Chain(chain, self.wallet.network());
        deep(|| self.operation(force_close(&self.wallet, &chain, &id, trial)))
    }

    /// The fees of forcing contract `id` (in hex) closed, checked before she
    /// does: its publication's, of her reserve in it, and a challenge's,
    /// of her largest coin on Bitcoin, against the rates `explorer` (its
    /// base URL, the one she chose, none to check nothing) recommends now,
    /// asked through the wallet's own route (Tor, if on). A warning, never
    /// a refusal. With the least coin to set aside for a challenge at the
    /// rate of `chain`'s last blocks if she holds none, as before.
    pub fn force_close_fees(
        &self,
        chain: Arc<dyn ChainSource>,
        id: String,
        explorer: Option<String>,
    ) -> Result<ForceCloseFees, LicashError> {
        let chain = Chain(chain, self.wallet.network());
        let rates = match explorer {
            Some(base) => self.runtime.block_on(recommended(&self.wallet, &base)),
            None => None,
        };
        self.runtime.block_on(force_close_fees(
            &self.wallet,
            &chain,
            self.tip(),
            &id,
            rates,
        ))
    }

    /// Close contract `id` (in hex) early with its hub, cooperatively, and
    /// claim what her notes there come to, up to its cap: they leave her
    /// balance and come to the wallet on Bitcoin with her reserve in the
    /// fold the hub signs, the protection over. The fold's txid; its
    /// recovery follows it (`RecoveryStage::Folding`), and files her claim
    /// on Bitcoin should the hub not fold. Refused for a contract not
    /// protecting yet, forced closed, or past its close, when its reserve
    /// comes back anyway; and for one too near its end to leave time for
    /// that, or whose lock owed to her only a forced close claims. Refused
    /// for one restored from a backup, until `confirm_unused` says it is
    /// the only copy in use. With `at_least`, refused before anything is
    /// spent if it would now claim fewer sat of her notes than that, as
    /// `close_preview` showed her.
    pub fn close_contract(
        &self,
        chain: Arc<dyn ChainSource>,
        id: String,
        confirm_unused: bool,
        at_least: Option<u64>,
    ) -> Result<String, LicashError> {
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let chain = Chain(chain, self.wallet.network());
        deep(|| self.operation(close(&self.wallet, &chain, &id, confirm_unused, at_least)))
    }

    /// What closing contract `id` (in hex) early would pay and cost her
    /// now, from this wallet alone: nothing is sent.
    pub fn close_preview(&self, id: String) -> Result<ClosePreview, LicashError> {
        close_preview(&self.wallet, self.tip(), &id)
    }

    /// The contracts forced closed, the oldest first, as last seen.
    pub fn recoveries(&self) -> Result<Vec<Recovery>, LicashError> {
        recoveries(self.wallet.path())
    }

    /// Give up forcing contract `id` closed, its notes back in the
    /// balance: only while `RecoveryStage::Claimed`.
    pub fn give_up_recovery(&self, id: String) -> Result<(), LicashError> {
        let id = contract_id(&id)?;
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        recovery::give_up(&self.wallet, self.wallet.path(), &id).map_err(failed)
    }

    /// Let forcing contract `id` closed pay up to `sats` in all for
    /// publishing its claim, past its reserve, the rest from her coins on
    /// Bitcoin: refused above what the contract holds.
    pub fn allow_publication_fee(&self, id: String, sats: u64) -> Result<(), LicashError> {
        let id = contract_id(&id)?;
        let _contracting = self
            .contracting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        recovery::allow_publication_fee(self.wallet.path(), &id, sats).map_err(failed)?;
        tracing::info!(id = %hex::encode(id), sats, "publication fee allowed");
        Ok(())
    }
}

/// The native wallet's way to pay a forced close's fees out of her notes:
/// through the providers announced on the relays its hubs name.
#[cfg(feature = "native")]
struct Announced<'a>(&'a Wallet);

#[cfg(feature = "native")]
impl Pays for Announced<'_> {
    async fn pay(
        &self,
        to: &str,
        amount: u64,
        record: &dyn Fn(&str) -> Result<(), LicashError>,
    ) -> Result<String, LicashError> {
        let wallet = self.0;
        // Discovery blocks on the wallet's runtime, whose future this is.
        tokio::task::block_in_place(|| {
            let quote = wallet.payout_quote(to.to_owned(), Some(amount), None)?;
            wallet
                .pay_out_recorded(quote, Some(amount), record)
                .map(|paying| paying.id)
        })
    }
}

#[cfg(feature = "native")]
impl Wallet {
    /// Pay out of her notes, to her own silent payment address, each coin
    /// her forced closes need of hers on Bitcoin to pay their fees
    /// ([`recovery::fee_needs`]): from her richest hub, through the
    /// provider preferred, recorded as awaited before it is made, else not
    /// made. One not paid out is left
    /// to her coins, as are its fees; nothing else held up.
    pub(super) fn fund_recoveries(&self, chain: &Chain) {
        deep(|| {
            self.runtime
                .block_on(fund_recoveries(&self.wallet, chain, &Announced(self)))
        });
    }

    /// Carry every forced close on as far as `chain` lets it, the wallet
    /// contracting: one that cannot go on holds up nothing else.
    pub(super) fn advance_recoveries(&self, chain: &Chain) {
        if let Err(e) = deep(|| self.runtime.block_on(advance(&self.wallet, chain))) {
            tracing::warn!("forced closes not carried on: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forced_close_of_an_older_core_reads_without_the_time_its_request_has() {
        let listed = Recovery {
            id: "00".repeat(32),
            stage: RecoveryStage::Claimed,
            irrevocable: false,
            claimed: 5,
            notes: 1,
            request: None,
            publication: None,
            timeout: None,
            sweep: None,
            next_at: None,
            error: None,
            response: None,
            deadline: None,
            proved: false,
            assertion: None,
            payout: None,
            corrected: None,
            received: None,
            fold: None,
            fee_capped: false,
            publish_by: None,
            request_deadline: None,
            request_blocks_left: None,
            safe_margin_ends: None,
            past_safe_margin: false,
            steps: vec![],
            reserve: Some(0),
        };
        // As an older core wrote it, without them: none, not a refusal.
        let mut json = serde_json::to_value(&listed).unwrap();
        for key in [
            "publish_by",
            "request_deadline",
            "request_blocks_left",
            "safe_margin_ends",
            "past_safe_margin",
            "reserve",
        ] {
            json.as_object_mut().unwrap().remove(key);
        }
        // Its reserve unknown, not none: an older core's contract is not
        // said to hold no reserve.
        let old: Recovery = serde_json::from_value(json).unwrap();
        assert_eq!(old.reserve, None);
        assert_eq!(
            Recovery {
                reserve: Some(0),
                ..old
            },
            listed
        );
    }

    #[test]
    fn a_publication_of_no_reserve_pays_at_the_chains_rate_not_at_what_a_reserve_affords() {
        let rate = FeeRate::from_sat_per_vb(7).unwrap();
        // The slim graph affords a few sat/vB of its slot and anchor: not
        // what her own coins pay at.
        assert_eq!(publication_rate(0, 1.4, rate), 7.0);
        assert_eq!(publication_rate(25_000, 3.5, rate), 3.5);
    }

    #[test]
    fn an_explorers_rates_read_as_its_least_and_its_hours() {
        let body = br#"{"fastestFee":5,"halfHourFee":4,"hourFee":3,"economyFee":2,"minimumFee":1}"#;
        assert_eq!(rates_of(body), Some((1.0, 3.0)));
        // Of fractions, as newer explorers answer.
        let body = br#"{"hourFee":1.5,"minimumFee":0.1}"#;
        assert_eq!(rates_of(body), Some((0.1, 1.5)));
        // An hour's below its least: its least.
        assert_eq!(
            rates_of(br#"{"hourFee":1,"minimumFee":2}"#),
            Some((2.0, 2.0))
        );
        // Not rates: none.
        assert_eq!(rates_of(b"<html>"), None);
        assert_eq!(rates_of(br#"{"hourFee":3}"#), None);
        assert_eq!(rates_of(br#"{"hourFee":3,"minimumFee":0}"#), None);
    }

    #[test]
    fn a_forced_closes_fees_are_enough_tight_or_insufficient_against_the_explorers_rates() {
        let fees = ForceCloseFees::of(Some((2.0, 10.0)), 12.0, 5.0, None);
        assert_eq!(fees.publication, FeeCheck::Enough);
        assert_eq!(fees.challenge, FeeCheck::Tight);
        let fees = ForceCloseFees::of(Some((2.0, 10.0)), 10.0, 1.9, Some(64_000));
        assert_eq!(fees.publication, FeeCheck::Enough);
        assert_eq!(fees.challenge, FeeCheck::Insufficient);
        assert_eq!(fees.challenge_shortfall, Some(64_000));
        // Not read: nothing known, nothing said of the rates.
        let fees = ForceCloseFees::of(None, 0.5, 0.5, None);
        assert_eq!(
            (fees.publication, fees.challenge, fees.minimum_rate),
            (FeeCheck::Unchecked, FeeCheck::Unchecked, None)
        );
    }

    /// The app's stages of a forced close the hub answered: its proof
    /// awaited, posted, challenged, paid.
    #[test]
    fn a_disputed_close_shows_its_own_stages() {
        let cases = [
            (Stage::Answered, RecoveryStage::Answered),
            (Stage::Asserted, RecoveryStage::Asserted),
            (Stage::Succeeding, RecoveryStage::Asserted),
            (Stage::Challenging, RecoveryStage::Challenging),
            (Stage::Challenged, RecoveryStage::Challenged),
            (Stage::Paid, RecoveryStage::Paid),
            (Stage::TimedOut, RecoveryStage::TimingOut),
            (Stage::Folding, RecoveryStage::Folding),
        ];
        for (s, shown) in cases {
            assert_eq!(stage(s), shown, "{}", s.as_str());
        }
    }

    #[test]
    fn the_steps_of_a_recovery_carry_over_with_their_ids_in_hex() {
        use bitcoin::hashes::Hash as _;
        let txid = bitcoin::Txid::from_byte_array([0xab; 32]);
        let held = recovery::Recovery {
            id: [1; 32],
            stage: Stage::Requested,
            irrevocable: true,
            claimed: 5_000,
            corrected: None,
            received: None,
            notes: 3,
            request: Some(txid),
            publication: None,
            requested_at: Some(100),
            timeout: None,
            timed_out_at: None,
            sweep: None,
            swept_at: None,
            next_at: Some(150),
            error: None,
            response: None,
            deadline: None,
            proved: false,
            assertion: None,
            asserted_at: None,
            challenge: None,
            payout: None,
            paid_at: None,
            fold: None,
            folded_at: None,
            fee_capped: false,
            publish_by: None,
            steps: vec![
                recovery::Step {
                    kind: recovery::StepKind::Request,
                    mark: recovery::Mark::Done,
                    txid: Some(txid),
                    height: Some(100),
                    by: None,
                    amount: None,
                },
                recovery::Step {
                    kind: recovery::StepKind::AnswerWindow,
                    mark: recovery::Mark::Now,
                    txid: None,
                    height: None,
                    by: Some(150),
                    amount: None,
                },
                recovery::Step {
                    kind: recovery::StepKind::Sweep,
                    mark: recovery::Mark::Next,
                    txid: None,
                    height: None,
                    by: None,
                    amount: None,
                },
            ],
        };
        let got = shown(&held, None).steps;
        let kinds: Vec<_> = got.iter().map(|s| (s.kind, s.mark)).collect();
        assert_eq!(
            kinds,
            [
                (RecoveryStepKind::Request, StepMark::Done),
                (RecoveryStepKind::AnswerWindow, StepMark::Now),
                (RecoveryStepKind::Sweep, StepMark::Next),
            ]
        );
        assert_eq!(got[0].txid, Some("ab".repeat(32)));
        assert_eq!((got[0].height, got[1].by), (Some(100), Some(150)));
        // The JSON the web and desktop apps read: snake_case values, and a
        // recovery written without steps reads as having none.
        let json = serde_json::to_value(&got[1]).unwrap();
        assert_eq!(json["kind"], "answer_window");
        assert_eq!(json["mark"], "now");
        let mut whole = serde_json::to_value(shown(&held, None)).unwrap();
        whole.as_object_mut().unwrap().remove("steps");
        let old: Recovery = serde_json::from_value(whole).unwrap();
        assert!(old.steps.is_empty());
    }

    #[test]
    fn the_last_block_her_claim_is_safe_in_carries_over_by_its_json_name() {
        let held = recovery::Recovery {
            id: [1; 32],
            stage: Stage::Published,
            irrevocable: true,
            claimed: 5_000,
            corrected: None,
            received: None,
            notes: 3,
            request: None,
            publication: None,
            requested_at: Some(100),
            timeout: None,
            timed_out_at: None,
            sweep: None,
            swept_at: None,
            next_at: None,
            error: None,
            response: None,
            deadline: None,
            proved: false,
            assertion: None,
            asserted_at: None,
            challenge: None,
            payout: None,
            paid_at: None,
            fold: None,
            folded_at: None,
            fee_capped: true,
            publish_by: Some(105),
            steps: vec![],
        };
        let got = shown(&held, None);
        assert_eq!(got.publish_by, Some(105));
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["publish_by"], 105);
        let none = shown(
            &recovery::Recovery {
                publish_by: None,
                ..held
            },
            None,
        );
        assert_eq!(
            serde_json::to_value(&none).unwrap()["publish_by"],
            serde_json::Value::Null
        );
    }
}
