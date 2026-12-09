//! Sending one coin paid on Bitcoin, whole, to an address there: the way
//! out for a person whose hub is down, which needs no hub and no swap
//! provider. The coin is never joined with another and no change is left:
//! the fee comes out of the coin, so that nothing but the one coin's spend
//! shows on the chain. Over the SDK's wallet on any transport, for the
//! native wallet (`crate::Wallet`) and the browser's to share; the app
//! reads the chain's fee estimate and broadcasts.
//!
//! A coin is *sendable* if the wallet holds it free: no transaction of the
//! wallet's spends it (a move to notes, a contract's funding, or a coin held
//! for a challenge's fee all reserve it so), and no contract being opened
//! will deposit it (`opening`, which the app says: see
//! `Wallet::sendable_coins`). The coin held back for a forced close's fees
//! and the coins its payouts paid it are hers, so they are sendable.
//!
//! What a spend that cannot be known to have reached the network does: it
//! stays recorded with its coin reserved, and the app's rounds broadcast it
//! again until it is in a block ([`CoinSent::sent`] is false meanwhile). A
//! spend another device of the seed took the coin's place of in a block is
//! given up by the wallet ([`licash_wallet::Wallet::silent_spend`] says none),
//! and so is no line of the history.
//!
//! What was sent is written down ([`COMPONENT`]), for the history and the
//! balance to tell a send from the other spends of the wallet's coins, which
//! no record of the wallet's own can: a move, a contract's funding and a
//! send are all its transactions of its coins. The component is made by the
//! first send and by nothing else: a wallet that never sent holds none, and
//! reading finds no send; one restored from a backup of an earlier build has
//! none until it sends.
//!
//! The money does not depend on it, but what is shown does: a coin a send
//! spent is told from one a move spent by it. So that it is never what keeps
//! a balance or a history from being read, a component that cannot be read
//! (of a version this build does not, as one restored from a newer build's
//! backup, half made, or with a row it cannot read) reads as no sends, as
//! another version of the payment notes does, and is logged. Until the file
//! is mended or the build is of its version, sends made before show as
//! moving to notes while pending, and are told no more once confirmed; a
//! send made meanwhile is still sent, its record refused.

use std::{collections::HashSet, path::Path};

use bitcoin::{hashes::Hash as _, FeeRate, OutPoint, Transaction, Txid};
use licash::spend::ChainProfile;
use licash_store::Kind;
use licash_wallet::{Payee, PaymentCode, SilentCoin, Transport, Wallet};
use rusqlite::params;

use crate::LicashError;

/// The blocks the fee rate quoted confirms within, as the chain estimates.
pub const FEE_BLOCKS: u16 = 6;

/// The dearest rate an estimate may be, in sat/vB: no source sane says more.
pub const MAX_FEE_RATE: FeeRate = FeeRate::from_sat_per_vb_u32(1_000);

/// A coin paid on Bitcoin that can be sent whole.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct SendableCoin {
    /// Its transaction and output, as `txid:vout`.
    pub coin: String,
    /// In sat.
    pub value: u64,
    /// The block it is in: coins are only ever found in blocks.
    pub height: u32,
    /// The coin held back for a forced close's fees while a contract
    /// runs: hers to send, but the app is to say that sending it leaves
    /// the contract without. Always false where there are no contracts.
    pub fee_coin: bool,
}

/// What sending a coin whole to an address would pay and cost.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct CoinSendQuote {
    /// The address as it will be paid: a silent payment address or an
    /// address on Bitcoin, without the URI it may have come in.
    pub to: String,
    /// In sat: all the coin less `fee`. Nothing comes back as change.
    pub pays: u64,
    /// In sat, taken from the coin.
    pub fee: u64,
    /// The rate `fee` is at, in sat/vB: what [`spend`] is given to pay
    /// exactly the fee shown.
    pub fee_rate: f64,
}

/// A coin sent.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "native", derive(uniffi::Record))]
pub struct CoinSent {
    /// The transaction's id.
    pub txid: String,
    /// Whether the network took it. False if the broadcast failed, which
    /// does not show it was never relayed: the spend is kept, its coin
    /// reserved, and the wallet's rounds broadcast it again until it is in
    /// a block. Not an error: the money is on its way or will be, and
    /// sending the coin again is refused as it is being spent.
    pub sent: bool,
}

/// The coins the wallet holds free to send, largest first: but those named
/// in `opening`, which contracts being opened will deposit. `fee_coin` is
/// the one held back for a forced close's fees, if any, which is flagged.
pub fn sendable<T: Transport>(
    wallet: &Wallet<T>,
    opening: &[OutPoint],
    fee_coin: Option<OutPoint>,
) -> Result<Vec<SendableCoin>, LicashError> {
    let mut coins: Vec<SilentCoin> = wallet
        .silent_coins()?
        .into_iter()
        .filter(|c| c.spending.is_none() && !opening.contains(&c.outpoint))
        .collect();
    coins.sort_by(|a, b| (b.value.cmp(&a.value)).then_with(|| a.outpoint.cmp(&b.outpoint)));
    Ok(coins
        .into_iter()
        .map(|c| SendableCoin {
            coin: c.outpoint.to_string(),
            value: c.value,
            height: c.height,
            fee_coin: Some(c.outpoint) == fee_coin,
        })
        .collect())
}

/// What the coins the wallet holds free that are named in `opening` are
/// worth, in sat: those contracts being opened will deposit, which
/// [`sendable`] leaves out though the balance counts them as onchain.
pub fn deposited<T: Transport>(
    wallet: &Wallet<T>,
    opening: &[OutPoint],
) -> Result<u64, LicashError> {
    Ok(wallet
        .silent_coins()?
        .iter()
        .filter(|c| c.spending.is_none() && opening.contains(&c.outpoint))
        .map(|c| c.value)
        .sum())
}

/// The rate to send at, given what the chain estimates for [`FEE_BLOCKS`]:
/// at least the least relayed, and refused above [`MAX_FEE_RATE`], which
/// no source sane says.
pub fn quoted_rate(estimate: Option<FeeRate>) -> Result<FeeRate, LicashError> {
    let rate = estimate.unwrap_or(FeeRate::BROADCAST_MIN);
    if rate > MAX_FEE_RATE {
        return Err(LicashError::Unavailable {
            reason: format!(
                "The fee estimate of {} sat/vB looks wrong: try again later.",
                rate.to_sat_per_vb_ceil()
            ),
        });
    }
    Ok(rate.max(FeeRate::BROADCAST_MIN))
}

/// What sending `coin` whole to `to` pays, and costs at `rate`.
pub fn quote<T: Transport>(
    wallet: &Wallet<T>,
    opening: &[OutPoint],
    coin: &str,
    to: &str,
    rate: FeeRate,
) -> Result<CoinSendQuote, LicashError> {
    let (payee, to) = payee(to, wallet.network())?;
    let coin = free_coin(wallet, opening, coin)?;
    let (pays, fee) = wallet
        .silent_spend_fee(&payee, coin.outpoint, None, rate)
        .map_err(too_small)?;
    Ok(CoinSendQuote {
        to,
        pays,
        fee,
        fee_rate: sat_per_vb(rate),
    })
}

/// The transaction sending `coin` whole to `to` at `fee_rate` sat/vB, as a
/// quote said it: recorded, with the coin reserved, for the app to
/// broadcast ([`sent`]).
pub fn spend<T: Transport>(
    wallet: &Wallet<T>,
    opening: &[OutPoint],
    coin: &str,
    to: &str,
    fee_rate: f64,
) -> Result<Transaction, LicashError> {
    let rate = rate_of(fee_rate)?;
    let (payee, to) = payee(to, wallet.network())?;
    let coin = free_coin(wallet, opening, coin)?;
    let tx = wallet
        .spend_silent_coin(payee, coin.outpoint, None, rate)
        .map_err(too_small)?;
    // The coin is reserved: a line of the history that cannot be written
    // is no reason to leave the spend unsent.
    if let Err(e) = record(wallet.path(), &tx, &to, &coin) {
        tracing::warn!(txid = %tx.compute_txid(), "a send not written down: {e:#}");
    }
    Ok(tx)
}

/// What the app says of `tx`, which it broadcast with the result
/// `broadcast`: see [`CoinSent::sent`].
pub fn sent(tx: &Transaction, broadcast: Result<(), String>) -> CoinSent {
    let txid = tx.compute_txid();
    if let Err(e) = &broadcast {
        tracing::warn!(%txid, "broadcast outcome unknown, kept to broadcast again: {e}");
    }
    CoinSent {
        txid: txid.to_string(),
        sent: broadcast.is_ok(),
    }
}

/// The component of the wallet's file that says which of its spends were
/// sends, made by the first. Its version is the only one this build reads.
pub const COMPONENT: &str = "sends";
const VERSION: i64 = 1;

/// No foreign keys, indexes or triggers: nothing an earlier build writing
/// the wallet's tables could trip over. Of the coin spent, what a line of
/// the history needs once the wallet's own record of it is gone.
const SCHEMA: &str = "
CREATE TABLE coin_sends (
    txid BLOB PRIMARY KEY,
    to_address TEXT NOT NULL,
    coin_txid BLOB NOT NULL,
    coin_vout INTEGER NOT NULL,
    coin_value INTEGER NOT NULL,
    coin_height INTEGER NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
";

/// A coin sent, as the history tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub txid: Txid,
    /// The address as it was paid ([`CoinSendQuote::to`]).
    pub to: String,
    /// In sat: what the payee got, which is all the coin but the fee.
    pub paid: u64,
    /// In sat; unknown while the wallet's record of the coin's value is
    /// not whole, as after a reorganization.
    pub fee: Option<u64>,
    /// The block the spend is in, once a scan saw it there.
    pub height: Option<u32>,
    /// Seconds since 1970, when it was made.
    pub at: i64,
    /// The coin it spent: its outpoint, value and block.
    pub coin: (OutPoint, u64, u32),
}

fn record(path: &Path, tx: &Transaction, to: &str, coin: &SilentCoin) -> anyhow::Result<()> {
    let mut c = licash_store::open(path, Kind::Wallet)?;
    licash_store::component(&mut c, COMPONENT, VERSION, SCHEMA)?;
    licash_store::write(&mut c, |t| -> anyhow::Result<()> {
        t.execute(
            "INSERT OR IGNORE INTO coin_sends
             (txid, to_address, coin_txid, coin_vout, coin_value, coin_height, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                tx.compute_txid().to_byte_array(),
                to,
                coin.outpoint.txid.to_byte_array(),
                coin.outpoint.vout,
                i64::try_from(coin.value)?,
                coin.height,
                licash_store::now()
            ],
        )?;
        Ok(())
    })
}

type Row = (Txid, String, OutPoint, u64, u32, i64);

/// The sends written down, oldest first: none if none ever was; an error if
/// the component is of a version this build does not read, or cannot be.
fn rows(path: &Path) -> anyhow::Result<Vec<Row>> {
    let Some(c) = licash_store::inspect(path, Kind::Wallet)? else {
        return Ok(Vec::new());
    };
    match licash_store::component_version(&c, COMPONENT)? {
        Some(VERSION) => {}
        Some(v) => anyhow::bail!("sends of version {v}, this build reads {VERSION}"),
        None => return Ok(Vec::new()),
    }
    let mut stmt = c.prepare(
        "SELECT txid, to_address, coin_txid, coin_vout, coin_value, coin_height, created_at
         FROM coin_sends ORDER BY created_at, txid",
    )?;
    let rows = stmt.query_map([], |r| {
        let txid = |i| r.get::<_, [u8; 32]>(i).map(Txid::from_byte_array);
        let coin = OutPoint::new(txid(2)?, r.get(3)?);
        Ok((
            txid(0)?,
            r.get(1)?,
            coin,
            r.get::<_, i64>(4)?.max(0) as u64,
            r.get(5)?,
            r.get(6)?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The sends written down, none if they cannot be read: said, and gone on
/// without them.
fn readable(path: &Path) -> Vec<Row> {
    rows(path).unwrap_or_else(|e| {
        tracing::warn!("the sends written down are not read: {e:#}");
        Vec::new()
    })
}

/// The transactions of the wallet's sends: what its coins spent by them are
/// not, to a balance or a history, a move to notes.
pub fn sent_txids(path: &Path) -> HashSet<Txid> {
    readable(path).into_iter().map(|r| r.0).collect()
}

/// The blocks of the coins the wallet sent, whose times a history is to
/// place the lines of them by.
pub fn coin_heights(path: &Path) -> Vec<u32> {
    readable(path).into_iter().map(|r| r.4).collect()
}

/// The sends of the wallet, oldest first, as its own record of each spend
/// stands: one it gave up, or never recorded, is none.
pub fn made<T: Transport>(wallet: &Wallet<T>) -> Result<Vec<Made>, LicashError> {
    let mut made = Vec::new();
    for (txid, to, outpoint, value, height, at) in readable(wallet.path()) {
        let Some(spend) = wallet.silent_spend(&txid)? else {
            continue;
        };
        made.push(Made {
            txid,
            to,
            paid: spend.tx.output.iter().map(|o| o.value.to_sat()).sum(),
            fee: spend.fee,
            height: spend.height,
            at,
            coin: (outpoint, value, height),
        });
    }
    Ok(made)
}

/// Whom `to` names to pay on Bitcoin of `network`, and how it is written:
/// its silent payment address, else its address, as in a BIP321 URI or
/// bare. A URI's amount is not read: the whole coin is sent, as the quote
/// says.
pub fn payee(to: &str, network: ChainProfile) -> Result<(Payee, String), LicashError> {
    let not_bitcoin = || LicashError::invalid("That is not a Bitcoin address.");
    let code: PaymentCode = to.parse().map_err(|_| not_bitcoin())?;
    if code.licash.is_some() {
        return Err(not_bitcoin());
    }
    if code.check(network).is_err() {
        return Err(LicashError::invalid("That address is of another network."));
    }
    if let Some(silent) = code.silent {
        return Ok((silent.into(), silent.to_string()));
    }
    let address = code.address.ok_or_else(not_bitcoin)?.assume_checked();
    Ok((address.script_pubkey().into(), address.to_string()))
}

/// The coin at `coin` (`txid:vout`) if the wallet holds it free to send or
/// move whole: refused as invalid, in a sentence for the user, if not.
pub fn free_coin<T: Transport>(
    wallet: &Wallet<T>,
    opening: &[OutPoint],
    coin: &str,
) -> Result<SilentCoin, LicashError> {
    let outpoint: OutPoint = coin
        .parse()
        .map_err(|_| LicashError::invalid("That is not a coin of this wallet."))?;
    let mut held = wallet.silent_coins()?.into_iter();
    let Some(held) = held.find(|c| c.outpoint == outpoint) else {
        return Err(LicashError::invalid("That coin is not in this wallet."));
    };
    if held.spending.is_some() {
        return Err(LicashError::invalid("That coin is already being spent."));
    }
    if opening.contains(&outpoint) {
        return Err(LicashError::invalid(
            "That coin is set aside for a contract being opened.",
        ));
    }
    Ok(held)
}

/// A coin worth less than the dust and the fee is no payment.
fn too_small(e: licash_wallet::Error) -> LicashError {
    match e {
        licash_wallet::Error::Insufficient { .. } => {
            LicashError::invalid("This coin is too small to send after the fee.")
        }
        e => e.into(),
    }
}

fn sat_per_vb(rate: FeeRate) -> f64 {
    rate.to_sat_per_kwu() as f64 / 250.0
}

/// The rate of `sat_per_vb`, as [`CoinSendQuote::fee_rate`] says it: at
/// least the least relayed and at most [`MAX_FEE_RATE`].
fn rate_of(sat_per_vb: f64) -> Result<FeeRate, LicashError> {
    let least = FeeRate::BROADCAST_MIN.to_sat_per_kwu();
    let most = MAX_FEE_RATE.to_sat_per_kwu();
    let kwu = (sat_per_vb * 250.0).round();
    if !(kwu >= least as f64 && kwu <= most as f64) {
        return Err(LicashError::invalid("That fee rate is not one to send at."));
    }
    Ok(FeeRate::from_sat_per_kwu(kwu as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

    fn refused(to: &str, network: ChainProfile) -> String {
        match payee(to, network) {
            Err(LicashError::Invalid { reason }) => reason,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn an_address_or_a_uri_naming_one_is_the_payee_as_written_plainly() {
        let address = "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080";
        let (payee, to) = payee(address, REGTEST).unwrap();
        assert!(matches!(payee, Payee::Script(_)));
        assert_eq!(to, address);
        // Its amount is not the coin's: the quote says what is paid.
        let uri = format!("BITCOIN:{address}?amount=0.5&label=rent");
        assert_eq!(super::payee(&uri, REGTEST).unwrap().1, address);
    }

    #[test]
    fn what_is_no_address_of_the_network_is_refused_in_a_short_sentence() {
        assert_eq!(
            refused("garbage", REGTEST),
            "That is not a Bitcoin address."
        );
        assert_eq!(refused("", REGTEST), "That is not a Bitcoin address.");
        // A code to be paid in notes is no address on Bitcoin.
        assert_eq!(
            refused("licash:nonsense", REGTEST),
            "That is not a Bitcoin address."
        );
        let mainnet = "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4";
        assert_eq!(
            refused(mainnet, REGTEST),
            "That address is of another network."
        );
        assert_eq!(
            refused(&format!("bitcoin:{mainnet}?amount=1"), REGTEST),
            "That address is of another network."
        );
    }

    #[test]
    fn the_rate_sent_at_is_the_one_quoted_within_the_limits() {
        for sat in [1.0, 1.5, 2.0, 12.252, 1_000.0] {
            let rate = rate_of(sat).unwrap();
            assert_eq!(sat_per_vb(rate), sat);
        }
        for sat in [0.0, 0.5, 1_000.5, f64::NAN, f64::INFINITY, -3.0] {
            assert!(rate_of(sat).is_err(), "{sat}");
        }
    }

    #[test]
    fn the_estimate_is_at_least_the_least_relayed_and_never_an_absurd_one() {
        let rate = |sat: u64| FeeRate::from_sat_per_vb(sat).unwrap();
        assert_eq!(quoted_rate(None).unwrap(), FeeRate::BROADCAST_MIN);
        assert_eq!(
            quoted_rate(Some(FeeRate::from_sat_per_kwu(100))).unwrap(),
            FeeRate::BROADCAST_MIN
        );
        assert_eq!(quoted_rate(Some(rate(7))).unwrap(), rate(7));
        assert_eq!(quoted_rate(Some(rate(1_000))).unwrap(), rate(1_000));
        assert!(matches!(
            quoted_rate(Some(rate(1_001))),
            Err(LicashError::Unavailable { .. })
        ));
    }
}
