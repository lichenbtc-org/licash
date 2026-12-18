//! Deposits: coins paid on Bitcoin for notes, asked of a swap provider
//! (`deposits_via`), which pays them on with a lock of its own notes at the
//! hub.
//!
//! A deposit's address is a taproot output ([`Htlc`]) its provider claims
//! with the preimage, and the wallet takes back with its refund key after
//! the timeout. Once its notes are claimed the provider keeps the coins; a
//! deposit whose notes are never claimed returns to its payer after its
//! timeout ([`Wallet::refund_deposit`]).
//!
//! Deposits that earlier wallets asked of a hub, which takes none now, are
//! kept as they were: listed, and taken back by their refund after their
//! timeout, but never followed.

use bitcoin::{
    hashes::Hash,
    secp256k1::{Secp256k1, SecretKey, XOnlyPublicKey},
    Amount, FeeRate, OutPoint, ScriptBuf, Transaction, Txid, Weight,
};
use licash_api::{Depositing, Hex};
use licash_onchain::{cosign, deadline, deposit::Htlc};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension, Row};

use crate::{invalid, now, unavailable, Error, Transport, Wallet};

/// The share of a deposit's coin its refund made unattended pays its
/// miners at most: a twentieth, 5% ([`Wallet::refund_deposit_unattended`]).
pub const REFUND_SHARE: u64 = 20;

/// The rate of a refund weighing `weight` of a coin worth `value`, made
/// unattended: `estimate`, no more than pays a [`REFUND_SHARE`]th of
/// `value`, the least relayed at least.
fn unattended_rate(estimate: Option<FeeRate>, value: Amount, weight: Weight) -> FeeRate {
    let most = value.to_sat() / REFUND_SHARE;
    let cap = FeeRate::from_sat_per_kwu(most.saturating_mul(1_000) / weight.to_wu().max(1));
    estimate
        .unwrap_or(FeeRate::BROADCAST_MIN)
        .min(cap)
        .max(FeeRate::BROADCAST_MIN)
}

/// Blocks a hub's tip may move between its info and its answer: the
/// timeout it answers may be that much later than its info promises.
pub(crate) const TIP_MARGIN: u32 = 6;

/// A deposit asked for, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deposit {
    /// Its hash, in hex.
    pub hash: String,
    pub hub: String,
    /// The notes it locks to the wallet; the payment is worth the hub's
    /// fee on top.
    pub amount: u64,
    /// What to pay, once the hub answered.
    pub terms: Option<DepositTerms>,
    /// The payment, once its hub saw it confirm: `txid:vout` and height.
    pub funding: Option<(OutPoint, u32)>,
    /// The lock of the hub's notes to the wallet, once paid: the id of
    /// their receipt (in hex).
    pub lock: Option<String>,
    pub state: DepositState,
    pub created_at: i64,
    /// The swap provider it was asked of, in place of its hub
    /// ([`Wallet::deposit_through`]).
    pub provider: Option<String>,
}

impl Deposit {
    /// The height after which its payer may take its coins back: its
    /// timeout. None if its terms were never answered.
    pub fn refund_height(&self) -> Option<u32> {
        self.terms.as_ref().map(|terms| terms.timeout)
    }
}

/// Pay exactly `pays` to `address`, confirmed by block `fund_by`: the
/// coins are the payer's again after block `timeout`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepositTerms {
    pub address: String,
    pub pays: u64,
    pub fund_by: u32,
    pub timeout: u32,
}

/// Where a deposit stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DepositState {
    /// Waiting for its hub's terms, its payment, its depth or the claim.
    Open,
    /// Its notes kept.
    Received,
    /// Refused or canceled, its notes never claimed, and why: a payment
    /// made returns after the timeout ([`Wallet::refund_deposit`]).
    Canceled(String),
    /// Taken back by the refund of this id.
    Refunded(Txid),
}

/// The output a deposit of `hash` is paid to, as its terms were kept: its
/// claimer's `claim` key, the wallet's `refund` key and `timeout`.
fn kept_htlc(
    hash: &[u8; 32],
    refund: &SecretKey,
    claim: &[u8; 32],
    timeout: u32,
) -> Result<Htlc, Error> {
    Ok(Htlc {
        hash: *hash,
        claim: XOnlyPublicKey::from_slice(claim).map_err(invalid)?,
        refund: x_only(refund),
        timeout,
        sized: false,
    })
}

pub(crate) fn hash_id(hash: &str) -> Result<[u8; 32], Error> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(hash, &mut bytes)
        .map_err(|_| Error::Invalid(format!("not a deposit's hash: {hash}")))?;
    Ok(bytes)
}

/// A secret key drawn at random.
pub(crate) fn random_key() -> SecretKey {
    loop {
        let mut bytes = [0; 32];
        OsRng.fill_bytes(&mut bytes);
        if let Ok(key) = SecretKey::from_slice(&bytes) {
            return key;
        }
    }
}

pub(crate) fn x_only(key: &SecretKey) -> XOnlyPublicKey {
    key.x_only_public_key(&Secp256k1::new()).0
}

impl<T: Transport> Wallet<T> {
    /// Give up the deposit of `hash`, answered but never to be paid: the
    /// transaction to pay it given up unmade, `why`. Refused once its hub
    /// saw a payment to it, or the deposit is over. One made all the same
    /// returns after its timeout ([`Wallet::deposits_to_refund`]).
    pub fn give_up_deposit(&self, hash: &str, why: &str) -> Result<(), Error> {
        let key = hash_id(hash)?;
        let given_up = self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE deposits SET canceled = ?2
                 WHERE hash = ?1 AND lock IS NULL
                    AND NOT EXISTS (SELECT 1 FROM deposit_fundings f WHERE f.hash = deposits.hash)
                    AND done_at IS NULL AND canceled IS NULL AND refund IS NULL",
                params![key, why],
            )?)
        })?;
        if given_up == 0 {
            self.deposit_record(&key)?;
            return Err(Error::Invalid(format!(
                "deposit {hash} is paid or over: not given up"
            )));
        }
        tracing::info!(%hash, why, "deposit given up unpaid");
        Ok(())
    }

    /// Give up the deposit of `hash` its hub never answered: no address
    /// was named to pay, so nothing paid it. Refused once answered.
    pub fn abandon_deposit(&self, hash: &str) -> Result<(), Error> {
        let key = hash_id(hash)?;
        let given_up = self.store.write(|tx| {
            Ok(tx.execute(
                "UPDATE deposits SET canceled = 'abandoned before its hub answered'
                 WHERE hash = ?1 AND done_at IS NULL AND canceled IS NULL
                    AND NOT EXISTS (SELECT 1 FROM deposit_terms t WHERE t.hash = deposits.hash)",
                [key],
            )?)
        })?;
        if given_up == 0 {
            self.deposit_record(&key)?;
            return Err(Error::Invalid(format!(
                "deposit {hash} is answered or over: an address to pay was named"
            )));
        }
        tracing::info!(%hash, "deposit abandoned before its hub answered");
        Ok(())
    }
}

/// Record `terms`, checked to be those of `htlc`, as the hub's answer to
/// the deposit of `hash`.
pub(crate) fn keep_terms(
    tx: &rusqlite::Transaction,
    hash: &[u8; 32],
    htlc: &Htlc,
    terms: &Depositing,
    network: bitcoin::Network,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO deposit_terms (hash, claim_key, timeout_height, fund_by_height, address)
         SELECT ?1, ?2, ?3, ?4, ?5
         WHERE EXISTS (SELECT 1 FROM deposits WHERE hash = ?1 AND canceled IS NULL)
         ON CONFLICT (hash) DO UPDATE SET
            claim_key = excluded.claim_key, timeout_height = excluded.timeout_height,
            fund_by_height = excluded.fund_by_height, address = excluded.address",
        params![
            hash,
            htlc.claim.serialize(),
            terms.timeout,
            terms.fund_by,
            htlc.address(network).to_string(),
        ],
    )?;
    Ok(())
}

impl<T: Transport> Wallet<T> {
    /// Take the deposit of `hash` on: learn its hub's terms, then claim the
    /// notes its hub locks to the wallet once it is paid. Where it stands.
    pub async fn follow_deposit(&self, hash: &str) -> Result<Deposit, Error> {
        self.advance_deposit(&hash_id(hash)?).await
    }

    pub(crate) async fn advance_deposit(&self, hash: &[u8; 32]) -> Result<Deposit, Error> {
        let pending = |e: Error| match e {
            Error::Pending { .. } | Error::UnknownPayment(_) | Error::Unprotected { .. } => e,
            e => Error::Pending {
                id: hex::encode(hash),
                reason: e.to_string(),
            },
        };
        let advanced = self.advance_deposit_from(hash).await.map_err(pending);
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        match &advanced {
            Err(Error::Pending { reason, .. }) => waiting.insert(*hash, reason.clone()),
            _ => waiting.remove(hash),
        };
        drop(waiting);
        advanced?;
        self.deposit_record(hash)
    }
}

impl<T: Transport> Wallet<T> {
    /// Advance a deposit asked of a provider. One asked of a hub, as
    /// wallets did before hubs took none, is no longer followed.
    async fn advance_deposit_from(&self, hash: &[u8; 32]) -> Result<(), Error> {
        type Row = (String, [u8; 32], [u8; 32], (i64, i64), String, bool, bool);
        let row: Option<Row> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT r.url, d.preimage, d.refund_key, d.amount, d.pays, d.body,
                    EXISTS (SELECT 1 FROM deposit_terms t WHERE t.hash = d.hash),
                    d.done_at IS NULL AND d.canceled IS NULL AND d.refund IS NULL
                 FROM deposits d JOIN reach r ON r.hub = d.hub WHERE d.hash = ?1",
                [hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        (r.get(3)?, r.get(4)?),
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()?)
        })?;
        let (url, preimage, refund_key, (amount, pays), body, answered, open) =
            row.ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))?;
        let refund = SecretKey::from_slice(&refund_key).map_err(invalid)?;
        if !open {
            return Ok(());
        }
        if let Some(via) = self.store.read(|c| crate::deposits_via::via(c, hash))? {
            let asked = (preimage, &refund, (amount as u64, pays as u64));
            return self
                .advance_deposit_via(hash, (&url, &via), asked, &body, answered)
                .await;
        }
        Ok(())
    }

    /// Sign, with its claimer at `server` (its hub, or the provider it was
    /// asked of), the claimer's claim of the coin of the deposit of `hash`
    /// by the coin's key path, and hand it back: a signature alone on
    /// Bitcoin, none of the coin's script, hash or preimage. Once its notes
    /// are received only, recorded: the coin is its claimer's then, and the
    /// claim of it alone is signed, whatever it pays to. Asked once, at
    /// `paths` (the start, then the claim signed whole), as the claimer
    /// names [`licash_api::FEATURE_COSIGN`]; any failure leaves the claimer
    /// its claim by the script, as before.
    pub(crate) async fn cosign_deposit_claim(
        &self,
        hash: &[u8; 32],
        server: &str,
        (start, sweep): (String, String),
    ) {
        match self
            .cosign_deposit_claim_at(hash, server, (&start, &sweep))
            .await
        {
            Ok(true) => tracing::info!(
                hash = %hex::encode(hash), %server,
                "deposit's coin claimed by its key path, signed with its claimer"
            ),
            Ok(false) => {}
            Err(e) => tracing::info!(
                hash = %hex::encode(hash), %server,
                "deposit's coin left to its claimer's claim by the script: {e}"
            ),
        }
    }

    async fn cosign_deposit_claim_at(
        &self,
        hash: &[u8; 32],
        server: &str,
        (start, sweep): (&str, &str),
    ) -> Result<bool, Error> {
        type Kept = ([u8; 32], [u8; 32], u32, i64, [u8; 32], u32, bool);
        let kept: Option<Kept> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT d.refund_key, t.claim_key, t.timeout_height, d.pays, f.txid,
                    f.vout, d.done_at IS NOT NULL
                 FROM deposits d JOIN deposit_terms t ON t.hash = d.hash
                    JOIN deposit_fundings f ON f.hash = d.hash
                 WHERE d.hash = ?1",
                [hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?)
        })?;
        let Some((refund, claim, timeout, pays, txid, vout, received)) = kept else {
            return Ok(false);
        };
        // Its notes received, recorded: never before.
        if !received {
            return Ok(false);
        }
        let refund = SecretKey::from_slice(&refund).map_err(invalid)?;
        let htlc = kept_htlc(hash, &refund, &claim, timeout)?;
        let funding = OutPoint::new(Txid::from_byte_array(txid), vout);
        let value = Amount::from_sat(u64::try_from(pays).map_err(invalid)?);
        let (started, nonce) = cosign::start(&htlc, &refund).map_err(invalid)?;
        let offer: licash_api::CosignOffer = self
            .post_again(server, start, &licash_api::CosignStart::new(nonce))
            .await?;
        let theirs = |p: licash_api::Problem| unavailable(server, p.message);
        let tx: Transaction = bitcoin::consensus::deserialize(&offer.tx.0)
            .map_err(|e| unavailable(server, format!("not a transaction: {e}")))?;
        let (nonce, partial) = (
            offer.part.nonce().map_err(theirs)?,
            offer.part.partial().map_err(theirs)?,
        );
        let signed = started
            .finish(&tx, funding, value, &nonce, &partial)
            .map_err(|e| unavailable(server, e.to_string()))?;
        let signed = licash_api::Cosigned {
            tx: Hex(bitcoin::consensus::serialize(&signed)),
        };
        self.post_again::<serde_json::Value>(server, sweep, &signed)
            .await?;
        Ok(true)
    }
}

impl<T: Transport> Wallet<T> {
    pub(crate) fn cancel_deposit(&self, hash: &[u8; 32], reason: &str) -> Result<(), Error> {
        self.cancel_deposit_by(hash, reason, None)
    }

    /// [`Wallet::cancel_deposit`], recording the outcome of a provider
    /// the deposit was asked of as the cancelation is, if it changes the
    /// deposit.
    pub(crate) fn cancel_deposit_by(
        &self,
        hash: &[u8; 32],
        reason: &str,
        blame: Option<(&str, crate::market::Outcome)>,
    ) -> Result<(), Error> {
        tracing::warn!(hash = %hex::encode(hash), reason, "deposit canceled");
        self.store.write(|tx| {
            let canceled = tx.execute(
                "UPDATE deposits SET canceled = ?2
                 WHERE hash = ?1 AND done_at IS NULL AND canceled IS NULL",
                params![hash, reason],
            )?;
            if let (1, Some((provider, outcome))) = (canceled, blame) {
                let kind = crate::market::ProviderKind::Deposit;
                crate::market::record(tx, kind, provider, outcome, now())?;
            }
            Ok(())
        })
    }

    /// Take back `funding`, the payment worth `value` of the deposit of
    /// `hash`, paying `to` all of it but the fee at `rate`: a transaction
    /// that confirms after the deposit's timeout, recorded as the
    /// deposit's refund. Again, at a higher rate, to replace it. Refused
    /// once its notes were received: the coins are its hub's.
    pub fn refund_deposit(
        &self,
        hash: &str,
        funding: OutPoint,
        value: Amount,
        to: ScriptBuf,
        rate: FeeRate,
    ) -> Result<Transaction, Error> {
        self.make_refund(hash, funding, value, to, |_| rate)
    }

    /// [`Wallet::refund_deposit`] made with no one asked, at the chain's
    /// `estimate` (the least relayed without one), its fee a
    /// `REFUND_SHARE`th of `value` at most: a spike, or an estimate gone
    /// wrong, takes no more of the coin, whose refund then waits for fees
    /// to fall, or for its owner to pay more. At the least relayed even
    /// should that pay more, or no refund would ever be taken.
    pub fn refund_deposit_unattended(
        &self,
        hash: &str,
        funding: OutPoint,
        value: Amount,
        to: ScriptBuf,
        estimate: Option<FeeRate>,
    ) -> Result<Transaction, Error> {
        self.make_refund(hash, funding, value, to, |weight| {
            unattended_rate(estimate, value, weight)
        })
    }

    fn make_refund(
        &self,
        hash: &str,
        funding: OutPoint,
        value: Amount,
        to: ScriptBuf,
        rate: impl Fn(Weight) -> FeeRate,
    ) -> Result<Transaction, Error> {
        let hash = hash_id(hash)?;
        let (htlc, secret, timeout) = self.refund_htlc(&hash)?;
        let sized = htlc
            .refund_tx(funding, value, to.clone(), FeeRate::BROADCAST_MIN, &secret)
            .map_err(invalid)?;
        let tx = htlc
            .refund_tx(funding, value, to, rate(sized.weight()), &secret)
            .map_err(invalid)?;
        self.store.write(|t| {
            t.execute(
                "UPDATE deposits SET refund = ?2,
                     canceled = COALESCE(canceled, 'refunded by its owner')
                 WHERE hash = ?1",
                params![hash, bitcoin::consensus::serialize(&tx)],
            )?;
            Ok(())
        })?;
        let txid = tx.compute_txid();
        tracing::info!(hash = %hex::encode(hash), %txid, timeout, "deposit refund made");
        Ok(tx)
    }

    /// The address of the deposit of `hash`, the key that refunds it and
    /// its timeout: refused once its notes were received, or if its hub
    /// named none.
    fn refund_htlc(&self, hash: &[u8; 32]) -> Result<(Htlc, SecretKey, u32), Error> {
        type Row = ([u8; 32], Option<[u8; 32]>, Option<u32>, bool);
        let row: Option<Row> = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT d.refund_key, t.claim_key, t.timeout_height, d.done_at IS NOT NULL
                 FROM deposits d LEFT JOIN deposit_terms t ON t.hash = d.hash
                 WHERE d.hash = ?1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?)
        })?;
        let (refund_key, claim, timeout, received) =
            row.ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))?;
        if received {
            return Err(Error::Invalid(
                "its notes were received: the coins are its hub's".into(),
            ));
        }
        let (Some(claim), Some(timeout)) = (claim, timeout) else {
            return Err(Error::Invalid(
                "its hub named no address: nothing was paid to it".into(),
            ));
        };
        let secret = SecretKey::from_slice(&refund_key).map_err(invalid)?;
        let htlc = kept_htlc(hash, &secret, &claim, timeout)?;
        Ok((htlc, secret, timeout))
    }

    /// Make the refund of the deposit of `hash` again, faster: of the coin
    /// its refund takes, worth `value`, to where it pays, at `rate`, or at
    /// the least rate that takes its place if more, 1 sat/vB past its own
    /// at least ([`deadline::remake`]).
    /// Recorded as its refund, the one it replaces kept, which a block may
    /// hold yet ([`Wallet::settle_refund`]). `value` must be what that coin
    /// holds, as the chain shows it: else the refund could never confirm.
    /// Refused if none was made, or if the coin cannot pay more.
    pub fn speed_up_refund(
        &self,
        hash: &str,
        value: Amount,
        rate: FeeRate,
    ) -> Result<Transaction, Error> {
        let key = hash_id(hash)?;
        let (old, tx) = self.refund_remade(&key, value, rate)?;
        let txid = tx.compute_txid();
        let raw = bitcoin::consensus::serialize(&old);
        self.store.write(|t| {
            let stored: Option<Vec<u8>> =
                t.query_row("SELECT refund FROM deposits WHERE hash = ?1", [key], |r| {
                    r.get(0)
                })?;
            if stored.as_ref() != Some(&raw) {
                return Err(Error::Invalid("its refund was made again meanwhile".into()));
            }
            refund_versions(t, true)?;
            t.execute(
                "INSERT OR IGNORE INTO deposit_refunds (txid, hash, tx, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![old.compute_txid().to_byte_array(), key, raw, now()],
            )?;
            t.execute(
                "UPDATE deposits SET refund = ?2 WHERE hash = ?1",
                params![key, bitcoin::consensus::serialize(&tx)],
            )?;
            Ok(())
        })?;
        let replaced = old.compute_txid();
        tracing::info!(%hash, %replaced, %txid, "deposit refund sped up");
        Ok(tx)
    }

    /// The fee, in sat, [`Wallet::speed_up_refund`] of the same arguments
    /// pays, nothing recorded: what its owner is asked before it.
    pub fn speed_up_refund_fee(
        &self,
        hash: &str,
        value: Amount,
        rate: FeeRate,
    ) -> Result<u64, Error> {
        let (_, tx) = self.refund_remade(&hash_id(hash)?, value, rate)?;
        let paid: Amount = tx.output.iter().map(|o| o.value).sum();
        Ok(value.checked_sub(paid).unwrap_or(Amount::ZERO).to_sat())
    }

    /// The refund of the deposit of `hash` stored, and the one to take its
    /// place ([`Wallet::speed_up_refund`]).
    fn refund_remade(
        &self,
        hash: &[u8; 32],
        value: Amount,
        rate: FeeRate,
    ) -> Result<(Transaction, Transaction), Error> {
        let (htlc, secret, _) = self.refund_htlc(hash)?;
        let old = self.deposit_refund(&hex::encode(hash))?;
        let old = old.ok_or_else(|| Error::Invalid("no refund was made to speed up".into()))?;
        let (Some(input), Some(output)) = (old.input.first(), old.output.first()) else {
            return Err(Error::Invalid("its refund spends or pays nothing".into()));
        };
        let (funding, to) = (input.previous_output, output.script_pubkey.clone());
        let paid: Amount = old.output.iter().map(|o| o.value).sum();
        let old_fee = value.checked_sub(paid).unwrap_or(Amount::ZERO).to_sat();
        let past = old_fee
            .saturating_mul(1_000)
            .div_ceil(old.weight().to_wu().max(1))
            + 250;
        let rate = rate.max(FeeRate::from_sat_per_kwu(past));
        let build = |rate| htlc.refund_tx(funding, value, to.clone(), rate, &secret);
        let tx = deadline::remake(Some(&old), value, rate, build).map_err(invalid)?;
        let tx = tx.ok_or_else(|| Error::Invalid("its refund cannot pay more".into()))?;
        Ok((old, tx))
    }

    /// Take as the refund of the deposit of `hash` the one a block holds,
    /// of those it took the place of ([`Wallet::speed_up_refund`]), while
    /// its own is in none: its coin, paid to the wallet, found by a scan.
    /// The refund it takes the place of is kept as one of those, which a
    /// block may yet hold instead, after a reorganization. Its txid, if
    /// one is taken.
    pub fn settle_refund(&self, hash: &str) -> Result<Option<Txid>, Error> {
        let key = hash_id(hash)?;
        self.store.write(|t| {
            if !refund_versions(t, false)? {
                return Ok(None);
            }
            let found = |txid: &[u8; 32]| -> Result<bool, Error> {
                Ok(t.query_row(
                    "SELECT EXISTS (SELECT 1 FROM silent_coins WHERE txid = ?1 AND vout = 0)",
                    [txid],
                    |r| r.get(0),
                )?)
            };
            let current: Option<Vec<u8>> =
                t.query_row("SELECT refund FROM deposits WHERE hash = ?1", [key], |r| {
                    r.get(0)
                })?;
            let Some(current) = current else {
                return Ok(None);
            };
            let tx: Transaction = bitcoin::consensus::deserialize(&current).map_err(invalid)?;
            let current_txid = tx.compute_txid().to_byte_array();
            if found(&current_txid)? {
                return Ok(None);
            }
            let earlier: Vec<([u8; 32], Vec<u8>)> = {
                let mut stmt = t.prepare(
                    "SELECT txid, tx FROM deposit_refunds WHERE hash = ?1
                     ORDER BY created_at DESC, rowid DESC",
                )?;
                let rows = stmt.query_map([key], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<Result<_, _>>()?
            };
            for (txid, raw) in earlier {
                if !found(&txid)? {
                    continue;
                }
                t.execute(
                    "INSERT OR IGNORE INTO deposit_refunds (txid, hash, tx, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![current_txid, key, current, now()],
                )?;
                t.execute("DELETE FROM deposit_refunds WHERE txid = ?1", [txid])?;
                t.execute(
                    "UPDATE deposits SET refund = ?2 WHERE hash = ?1",
                    params![key, raw],
                )?;
                let txid = Txid::from_byte_array(txid);
                tracing::info!(%hash, %txid, "an earlier deposit refund was mined");
                return Ok(Some(txid));
            }
            Ok(None)
        })
    }
}

/// The component of the refunds of deposits made again faster
/// ([`Wallet::speed_up_refund`]): those they took the place of, any of
/// which a block may hold. None before any was: then the refund made is
/// the only one known.
const REFUNDS: &str = "deposit_refunds";
const REFUNDS_SCHEMA: &str = "
CREATE TABLE deposit_refunds (
    txid BLOB PRIMARY KEY CHECK (length(txid) = 32),
    hash BLOB NOT NULL,
    tx BLOB NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;";

/// Whether the wallet's file holds [`REFUNDS`], made if `create` and
/// absent: not if of a version this build does not read.
fn refund_versions(c: &rusqlite::Connection, create: bool) -> Result<bool, Error> {
    let version =
        licash_store::component_version(c, REFUNDS).map_err(|e| Error::Setup(e.to_string()))?;
    match version {
        Some(1) => Ok(c.table_exists(None, REFUNDS)?),
        None if create && !c.table_exists(None, REFUNDS)? => {
            licash_store::component_in(c, REFUNDS, 1, REFUNDS_SCHEMA)
                .map_err(|e| Error::Setup(e.to_string()))?;
            Ok(true)
        }
        Some(_) if create => Err(Error::Setup(format!(
            "{REFUNDS} of a version this build does not read"
        ))),
        _ => Ok(false),
    }
}

impl<T: Transport> Wallet<T> {
    /// The deposits whose coins, if paid, may be taken back at `tip`
    /// ([`Wallet::refund_deposit`]): an address named, past their timeout,
    /// not taken back yet, and canceled, their notes never claimed, or
    /// still open with no lock to them ever seen, so never claimed (their
    /// hub gone, say): the preimage the hub would take the coins with was
    /// never sent, and no lock to them is made so late. Paid or not:
    /// [`Deposit::funding`] is the payment its hub saw, none for one it
    /// did not (made too late, say), which only its payer knows of.
    pub fn deposits_to_refund(&self, tip: u32) -> Result<Vec<Deposit>, Error> {
        let mut due = self.deposits()?;
        due.retain(|d| {
            let past = d.refund_height().is_some_and(|height| tip >= height);
            let never_locked = d.state == DepositState::Open && d.lock.is_none();
            past && (matches!(d.state, DepositState::Canceled(_)) || never_locked)
        });
        Ok(due)
    }

    /// The refund made of the deposit of `hash`, if one was: to hand the
    /// network again until it confirms.
    pub fn deposit_refund(&self, hash: &str) -> Result<Option<Transaction>, Error> {
        let key = hash_id(hash)?;
        let raw: Option<Option<Vec<u8>>> = self.store.read(|c| {
            Ok(
                c.query_row("SELECT refund FROM deposits WHERE hash = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?,
            )
        })?;
        let raw = raw.ok_or_else(|| Error::UnknownPayment(hash.to_owned()))?;
        raw.map(|tx| bitcoin::consensus::deserialize(&tx).map_err(invalid))
            .transpose()
    }

    /// The deposits asked for, newest first.
    pub fn deposits(&self) -> Result<Vec<Deposit>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(&format!(
                "{} ORDER BY d.created_at DESC, d.rowid DESC",
                deposits(c)?
            ))?;
            let rows = stmt.query_map([], deposit_of)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The deposit of `hash`.
    pub fn deposit_of(&self, hash: &str) -> Result<Deposit, Error> {
        self.deposit_record(&hash_id(hash)?)
    }

    pub(crate) fn deposit_record(&self, hash: &[u8; 32]) -> Result<Deposit, Error> {
        self.store.read(|c| {
            let query = format!("{} WHERE d.hash = ?1", deposits(c)?);
            c.query_row(&query, [hash], deposit_of)
                .optional()?
                .ok_or_else(|| Error::UnknownPayment(hex::encode(hash)))
        })
    }

    /// The deposits under way, oldest first.
    pub(crate) fn open_deposits(&self) -> Result<Vec<[u8; 32]>, Error> {
        self.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT hash FROM deposits
                 WHERE done_at IS NULL AND canceled IS NULL AND refund IS NULL
                 ORDER BY created_at, rowid",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

/// The query of the deposits, read by [`deposit_of`]: with the provider
/// each was asked of, in a file whose wallet asked any of one.
fn deposits(c: &rusqlite::Connection) -> Result<String, Error> {
    let provider = match crate::deposits_via::kept(c)? {
        true => "(SELECT p.provider FROM deposit_providers p WHERE p.hash = d.hash)",
        false => "NULL",
    };
    Ok(format!(
        "SELECT d.hash, r.url, d.amount, t.address, t.timeout_height, d.pays,
            t.fund_by_height, f.txid, f.vout, f.height, d.done_at IS NOT NULL, d.canceled,
            d.refund, d.created_at, d.lock, {provider}
         FROM deposits d JOIN reach r ON r.hub = d.hub
         LEFT JOIN deposit_terms t ON t.hash = d.hash
         LEFT JOIN deposit_fundings f ON f.hash = d.hash"
    ))
}

fn deposit_of(r: &Row<'_>) -> rusqlite::Result<Deposit> {
    let terms = match (r.get(3)?, r.get(4)?, r.get(6)?) {
        (Some(address), Some(timeout), Some(fund_by)) => Some(DepositTerms {
            address,
            pays: r.get::<_, i64>(5)? as u64,
            fund_by,
            timeout,
        }),
        _ => None,
    };
    let funding = match (r.get::<_, Option<[u8; 32]>>(7)?, r.get(8)?, r.get(9)?) {
        (Some(txid), Some(vout), Some(height)) => Some((
            OutPoint {
                txid: Txid::from_byte_array(txid),
                vout,
            },
            height,
        )),
        _ => None,
    };
    let refunded = match r.get::<_, Option<Vec<u8>>>(12)? {
        Some(raw) => {
            let tx: Transaction = bitcoin::consensus::deserialize(&raw).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(12, rusqlite::types::Type::Blob, e.into())
            })?;
            Some(tx.compute_txid())
        }
        None => None,
    };
    let state = match (
        refunded,
        r.get::<_, bool>(10)?,
        r.get::<_, Option<String>>(11)?,
    ) {
        (Some(txid), _, _) => DepositState::Refunded(txid),
        (None, true, _) => DepositState::Received,
        (None, false, Some(reason)) => DepositState::Canceled(reason),
        (None, false, None) => DepositState::Open,
    };
    Ok(Deposit {
        hash: hex::encode(r.get::<_, [u8; 32]>(0)?),
        hub: r.get(1)?,
        amount: r.get::<_, i64>(2)? as u64,
        terms,
        funding,
        lock: r.get::<_, Option<Vec<u8>>>(14)?.map(hex::encode),
        state,
        created_at: r.get(13)?,
        provider: r.get(15)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refund_made_unattended_pays_the_estimate_up_to_a_twentieth_of_its_coin() {
        let (weight, value) = (Weight::from_wu(600), Amount::from_sat(100_000));
        let per_vb = |sat: u64| FeeRate::from_sat_per_vb(sat).unwrap();
        let fee = |rate: FeeRate| rate.fee_wu(weight).unwrap().to_sat();
        assert_eq!(unattended_rate(Some(per_vb(3)), value, weight), per_vb(3));
        assert_eq!(unattended_rate(None, value, weight), FeeRate::BROADCAST_MIN);
        // A spike, or an estimate gone wrong: a twentieth of the coin.
        let capped = unattended_rate(Some(per_vb(500)), value, weight);
        assert!(capped < per_vb(500));
        assert!(
            fee(capped) <= 5_000 && fee(capped) > 4_990,
            "{}",
            fee(capped)
        );
        // A coin too small for that: the least relayed all the same.
        let small = Amount::from_sat(1_000);
        let least = unattended_rate(Some(per_vb(10)), small, weight);
        assert_eq!(least, FeeRate::BROADCAST_MIN);
    }
}
