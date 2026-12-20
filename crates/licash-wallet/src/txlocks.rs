//! Locks of a transaction's terms: a CoinJoin's taker pays several makers
//! their change in ecash, atomically with the transaction `X` it builds.
//!
//! The payer ([`Wallet::lock_tx`]) records a lock whose pay branch pays each
//! payee, then has its hub certify it and hands each payee a [`TxHandover`]:
//! everything the payee needs to check the lock and, should its hub fail it,
//! claim it on Bitcoin. A payee ([`Wallet::accept_tx_lock`]) takes the lock
//! only if it pays exactly what it expects, within the terms it wants, and
//! a contract of its own of graph 20 or later claims it (a contract of an
//! earlier graph cannot read it, and a claim naming it is ineligible); it
//! records the lock as owed before it relies on it.
//!
//! Both roles then ask the hub to decide the lock ([`Wallet::follow_lock`]
//! for a payer, [`Wallet::follow_owed_tx_lock`] for a payee): the pay branch
//! once `X` is buried in its window, or by default once the lock expired at
//! depth; the refund branch once a conflict of `X` is.

use licash::{
    address::Address,
    amount::Msat,
    authorization::Authorization,
    chain::{Checkpoint, Transaction},
    claim::Branch,
    crypto::Signature,
    note::Keyset,
    source::Certificate,
    spend::{Proposal, ProposalId, TimedLock, TxTerms},
};
use licash_api::{Code, Decided, Info, Issued, Locks, Settled, FEATURE_TX_LOCKS};
use rusqlite::{params, OptionalExtension};

use crate::locks::Voiding;
use crate::{
    hub_url, invalid, msat, now, outputs, payment_id, prove, sql, unavailable, Error, Revealing,
    Transport, Wallet,
};

/// The most bytes of the transaction a lock names that the wallet reads.
const MAX_TX_BYTES: usize = 4_000_000;

/// The first byte of a [`TxHandover`], and its version.
const TAG: &[u8; 4] = b"LCTL";
const VERSION: u8 = 1;

/// What a payer chooses of a transaction lock's terms, each by default as
/// the hub admits.
#[derive(Clone, Copy, Debug, Default)]
pub struct TxLockTerms {
    /// The block above which `X` and its conflicts count: the hub's height
    /// by default, which is the least it admits.
    pub start: Option<u32>,
    /// The block below which they count: the latest the hub admits by
    /// default.
    pub expiry: Option<u32>,
    /// The depth they must be buried at: at least the hub's own least.
    pub depth: Option<u32>,
}

/// What a payee requires of a lock it accepts ([`Wallet::accept_tx_lock`]).
#[derive(Clone, Copy, Debug)]
pub struct TxExpected {
    /// The id of the transaction `X`.
    pub txid: [u8; 32],
    /// What the lock pays the wallet, exactly.
    pub amount: Msat,
    /// The least depth `X` is buried at for the pay branch.
    pub min_depth: u32,
    /// The latest block the lock may expire at.
    pub latest_expiry: u32,
}

/// A transaction lock a payer hands one of its payees, as bytes:
/// `"LCTL" ‖ 1 ‖ url(u16 ‖ utf8) ‖ keyset(32) ‖ index(u32) ‖
/// proposal(u32 ‖ bytes) ‖ certificate(u32 ‖ bytes) ‖ signatures(u16 ‖ 64
/// each) ‖ anchor(u16 ‖ bytes) ‖ transaction(u32 ‖ bytes)`, all integers
/// big-endian: the hub's URL, its keyset's id, the payee's position among
/// the pay branch's outputs, the proposal as its commitment bytes
/// ([`Proposal::commitment_bytes`]), the hub's certificate, the payer's
/// owner signatures, the checkpoint its terms name, and `X` without
/// witnesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxHandover {
    pub hub: String,
    pub keyset: [u8; 32],
    pub index: u32,
    pub proposal: Vec<u8>,
    pub certificate: Vec<u8>,
    pub signatures: Vec<[u8; 64]>,
    pub anchor: Vec<u8>,
    pub transaction: Vec<u8>,
}

impl TxHandover {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = TAG.to_vec();
        bytes.push(VERSION);
        bytes.extend((self.hub.len() as u16).to_be_bytes());
        bytes.extend(self.hub.as_bytes());
        bytes.extend(self.keyset);
        bytes.extend(self.index.to_be_bytes());
        for part in [&self.proposal, &self.certificate] {
            bytes.extend((part.len() as u32).to_be_bytes());
            bytes.extend(part);
        }
        bytes.extend((self.signatures.len() as u16).to_be_bytes());
        for signature in &self.signatures {
            bytes.extend(signature);
        }
        bytes.extend((self.anchor.len() as u16).to_be_bytes());
        bytes.extend(&self.anchor);
        bytes.extend((self.transaction.len() as u32).to_be_bytes());
        bytes.extend(&self.transaction);
        bytes
    }

    /// Refused unless `bytes` are exactly one handover of this version.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let bad = |why: &str| Error::Invalid(format!("a transaction lock's handover: {why}"));
        let mut r = Reader(bytes);
        if r.take(4).ok_or_else(|| bad("too short"))? != TAG {
            return Err(bad("not one"));
        }
        if r.take(1).ok_or_else(|| bad("too short"))?[0] != VERSION {
            return Err(bad("of another version"));
        }
        let short = || bad("cut short");
        let len = r.u16().ok_or_else(short)? as usize;
        let hub = String::from_utf8(r.take(len).ok_or_else(short)?.to_vec())
            .map_err(|_| bad("a URL that is not text"))?;
        let keyset = r.array::<32>().ok_or_else(short)?;
        let index = r.u32().ok_or_else(short)?;
        let len = r.u32().ok_or_else(short)? as usize;
        let proposal = r.take(len).ok_or_else(short)?.to_vec();
        let len = r.u32().ok_or_else(short)? as usize;
        let certificate = r.take(len).ok_or_else(short)?.to_vec();
        let count = r.u16().ok_or_else(short)? as usize;
        let mut signatures = Vec::new();
        for _ in 0..count {
            signatures.push(r.array::<64>().ok_or_else(short)?);
        }
        let len = r.u16().ok_or_else(short)? as usize;
        let anchor = r.take(len).ok_or_else(short)?.to_vec();
        let len = r.u32().ok_or_else(short)? as usize;
        let transaction = r.take(len).ok_or_else(short)?.to_vec();
        if !r.0.is_empty() {
            return Err(bad("bytes after its end"));
        }
        Ok(Self {
            hub,
            keyset,
            index,
            proposal,
            certificate,
            signatures,
            anchor,
            transaction,
        })
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }
}

/// A transaction lock that pays the wallet, as it accepted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxOwed {
    pub id: String,
    pub hub: String,
    pub txid: [u8; 32],
    /// What its pay branch pays the wallet.
    pub amount: Msat,
    pub start: u32,
    pub expiry: u32,
    pub depth: u32,
    /// The branch its hub issued and the wallet kept, if any.
    pub settled: Option<Settled>,
    pub created_at: i64,
}

/// Transaction locks.
impl<T: Transport> Wallet<T> {
    /// Lock what `payees` are paid through the hub at `url` until `X`, the
    /// transaction `transaction` (unsigned, without witnesses), is buried in
    /// the window of `terms` or a conflict of it is: the pay branch pays each
    /// payee its amount, the hub its lock fee, and returns the change; the
    /// refund branch returns all but its flat fee. Recorded, its notes taken,
    /// before the hub hears of it, as any lock is. Refused unless the hub
    /// names [`FEATURE_TX_LOCKS`].
    ///
    /// The lock, and a handover for each of `payees`, in their order, once
    /// the hub certified it. A hub that does not answer leaves it pending:
    /// [`Wallet::follow_lock`] takes it on, [`Wallet::tx_handovers`] then
    /// makes the handovers.
    pub async fn lock_tx(
        &self,
        url: &str,
        payees: &[(Address, Msat)],
        transaction: &[u8],
        terms: TxLockTerms,
    ) -> Result<(crate::Lock, Vec<TxHandover>), Error> {
        let url = hub_url(url)?;
        let txid = Transaction::parse(transaction, MAX_TX_BYTES)?.txid();
        let total = payees
            .iter()
            .try_fold(Msat::ZERO, |sum, (_, amount)| sum.checked_add(*amount))
            .filter(|total| !total.is_zero() && payees.iter().all(|(_, a)| !a.is_zero()))
            .ok_or_else(|| Error::Invalid("nothing to lock to a payee".into()))?;
        let (hub, info) = self.refresh_info(&url).await?;
        if !info.features.iter().any(|f| f == FEATURE_TX_LOCKS) {
            return Err(Error::Invalid(format!(
                "hub {url} takes no transaction locks ({FEATURE_TX_LOCKS})"
            )));
        }
        let fees = self.agreed_fees(hub, &url, &info)?;
        let locks = info.locks.as_ref().ok_or_else(|| {
            Error::Invalid(format!("hub {url} follows no chain: it takes no locks"))
        })?;
        let checkpoint = locks.checkpoint().map_err(|p| unavailable(&url, p))?;
        let depth = terms.depth.unwrap_or(0).max(locks.tx_depth());
        let start = terms.start.unwrap_or(locks.height);
        let expiry = self.lock_expiry(&url, locks, depth, terms.expiry)?;
        if expiry <= start
            || expiry
                > locks
                    .latest_expiry(depth)
                    .map_err(|p| unavailable(&url, p))?
        {
            return Err(Error::Invalid(format!(
                "expiry {expiry} outside what hub {url} admits above block {start}"
            )));
        }
        let (keyset, selection) = self
            .unspent_selection(&url, || {
                self.select(hub, total, payees.len(), &fees.locking())
                    .map(Some)
            })
            .await?
            .expect("a selection picked");
        let refund_fee = fees.refunding().due(1);
        let returned = selection
            .total
            .checked_sub(refund_fee)
            .filter(|returned| !returned.is_zero())
            .ok_or(Error::Insufficient {
                needed: refund_fee.saturating_add(Msat::from_msat(1)),
                available: selection.total,
            })?;
        let me = self.address();
        let mut parts = payees.to_vec();
        if !selection.change().is_zero() {
            parts.push((me, selection.change()));
        }
        most_outputs(&info, parts.len())?;
        let notes = self.notes_of(&keyset, &selection.inputs)?;
        let ephemeral = licash::address::Ephemeral::random();
        let tx_terms = TxTerms::new(
            checkpoint.profile(),
            checkpoint.commitment(),
            start,
            expiry,
            depth,
            txid,
        )?;
        let refund = outputs(&keyset, &ephemeral, Branch::Refund, &[(me, returned)])?;
        let pay = outputs(&keyset, &ephemeral, Branch::Pay, &parts)?;
        let positions: Vec<u32> = (0..payees.len())
            .map(|i| pay.order.iter().position(|&o| o == i).expect("each part") as u32)
            .collect();
        let timed = TimedLock::new(tx_terms, refund.outputs, refund_fee)?;
        let proposal = Proposal::new(
            &keyset,
            notes.iter().map(|n| n.message().clone()).collect(),
            ephemeral.public(),
            pay.outputs,
            selection.fee,
            Some(timed),
        )?;
        let id = proposal.id();
        let openings: Vec<_> = pay.openings.into_iter().chain(refund.openings).collect();
        let witness = prove(&keyset, &proposal, &notes, &openings)?;
        let signed = self.sign_as_owner(&keyset, proposal, Authorization::Plain)?;
        let request = serde_json::to_string(
            &licash_api::Lock::new(&signed, &witness).with_transaction(transaction),
        )
        .map_err(invalid)?;
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO locks
                    (id, hub, payee, hash, expiry_height, amount, fee, request, created_at,
                     tx_bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    id.as_bytes(),
                    hub,
                    payees[0].0.to_bytes().to_vec(),
                    txid,
                    expiry,
                    sql(total)?,
                    sql(selection.fee)?,
                    request,
                    now(),
                    transaction,
                ],
            )?;
            for (i, (payee, amount)) in payees.iter().enumerate() {
                tx.execute(
                    "INSERT INTO lock_payees (id, position, payee, amount)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        id.as_bytes(),
                        positions[i],
                        payee.to_bytes().to_vec(),
                        sql(*amount)?
                    ],
                )?;
            }
            crate::take(tx, &id, crate::Spender::Lock, &selection.inputs)
        })?;
        tracing::info!(id = %hex::encode(id.as_bytes()), %url, %total, expiry, "locking on a transaction");
        let lock = self.advance_lock(&id, Some(locks.height)).await?;
        let handovers = self.tx_handovers(&lock.id).await?;
        Ok((lock, handovers))
    }

    /// The handovers of the transaction lock `id` this wallet made, one for
    /// each payee in the order it was made for, once its hub certified it.
    pub async fn tx_handovers(&self, id: &str) -> Result<Vec<TxHandover>, Error> {
        let id = payment_id(id)?;
        let (url, hub, tx_bytes, certified): (String, i64, Option<Vec<u8>>, bool) = self
            .store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT r.url, l.hub, l.tx_bytes, l.certificate IS NOT NULL
                     FROM locks l JOIN reach r ON r.hub = l.hub WHERE l.id = ?1",
                    [id.as_bytes()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?)
            })?
            .ok_or_else(|| Error::UnknownPayment(hex::encode(id.as_bytes())))?;
        let tx_bytes =
            tx_bytes.ok_or_else(|| Error::Invalid("a hash lock has no handover".into()))?;
        if !certified {
            return Err(Error::Invalid(
                "the lock is not certified yet: follow it first".into(),
            ));
        }
        let positions: Vec<u32> = self.store.read(|c| {
            let mut stmt =
                c.prepare("SELECT position FROM lock_payees WHERE id = ?1 ORDER BY rowid")?;
            let rows = stmt.query_map([id.as_bytes()], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let (_, _, _, view) = self.lock_view(&url, &id).await?;
        let (Some(signatures), Some(anchor)) = (&view.signatures, &view.checkpoint) else {
            return Err(unavailable(
                &url,
                "it showed no signatures or checkpoint of the lock",
            ));
        };
        let _ = hub;
        Ok(positions
            .into_iter()
            .map(|index| TxHandover {
                hub: url.clone(),
                keyset: *view.proposal.keyset_id(),
                index,
                proposal: view.proposal.commitment_bytes(),
                certificate: view.certificate.to_bytes(),
                signatures: signatures.iter().map(|s| s.0).collect(),
                anchor: anchor.to_bytes(),
                transaction: tx_bytes.clone(),
            })
            .collect())
    }

    /// Take the lock `blob` hands over ([`TxHandover`]) if it pays this
    /// wallet exactly `expected.amount` at the position it names, waits for
    /// transaction `expected.txid`, is certified by the hub of a keyset the
    /// wallet knows, is buried at `expected.min_depth` at least and expires
    /// by `expected.latest_expiry`, and a contract of the wallet's of graph
    /// 20 or later claims it on Bitcoin should its hub fail to pay it
    /// ([`Wallet::guard_reveals`]'s guard, which says so of a transaction
    /// lock); else refused, nothing recorded. Accepted, it is recorded as
    /// owed, which [`Wallet::resume`] takes on. Accepting it again is the
    /// same.
    pub async fn accept_tx_lock(
        &self,
        blob: &[u8],
        expected: &TxExpected,
    ) -> Result<TxOwed, Error> {
        let handed = TxHandover::from_bytes(blob)?;
        let url = hub_url(&handed.hub)?;
        let (hub, _) = self.hub(&url)?;
        let (_, info) = self.refresh_info(&url).await?;
        let keyset = (self.keysets(hub)?.into_iter())
            .find(|k| *k.id() == handed.keyset)
            .ok_or_else(|| Error::Invalid(format!("not a keyset of hub {url}")))?;
        let proposal = Proposal::from_commitment_bytes(&handed.proposal)?;
        let certificate = Certificate::from_bytes(&keyset, &handed.certificate)?;
        let signatures: Vec<Signature> = handed.signatures.iter().map(|s| Signature(*s)).collect();
        certificate.authenticate_source(&keyset, &proposal, &signatures)?;
        let terms = (proposal.lock())
            .and_then(|lock| lock.terms().tx())
            .ok_or_else(|| Error::Invalid("not a lock of a transaction's terms".into()))?
            .clone();
        let anchor = Checkpoint::from_bytes(&handed.anchor)?;
        if anchor.commitment() != *terms.checkpoint() || terms.profile() != self.network {
            return Err(Error::Invalid(
                "the lock's checkpoint is not the one its terms name, or of another chain".into(),
            ));
        }
        let refuse = |why: String| Err(Error::Invalid(format!("the transaction lock {why}")));
        let named = Transaction::parse(&handed.transaction, MAX_TX_BYTES)?.txid();
        if named != *terms.txid() || *terms.txid() != expected.txid {
            return refuse("waits for another transaction".into());
        }
        if terms.depth() < expected.min_depth {
            return refuse(format!(
                "is buried at depth {}, below the {} expected",
                terms.depth(),
                expected.min_depth
            ));
        }
        if terms.expiry() > expected.latest_expiry {
            return refuse(format!(
                "expires at block {}, after the {} expected",
                terms.expiry(),
                expected.latest_expiry
            ));
        }
        let pay: Vec<_> = (self.received(&keyset, &proposal, None)?.into_iter())
            .filter(|r| r.branch == Branch::Pay)
            .collect();
        let amount = match pay.as_slice() {
            [one] if one.position == handed.index => one.derivation.amount(),
            _ => return refuse("does not pay the wallet one output, at the position named".into()),
        };
        if amount != expected.amount {
            return refuse(format!(
                "pays {amount}, not the {} expected",
                expected.amount
            ));
        }
        let hub_height = info.locks.as_ref().map_or(0, |l| l.height);
        let tip = self.tip()?.unwrap_or(0).max(hub_height);
        if tip >= terms.expiry() {
            return refuse("expired already".into());
        }
        self.protected_tx(&url, &keyset, &anchor, &terms, amount, tip)
            .await?;
        let id = proposal.id();
        self.store.write(|t| {
            t.execute(
                "INSERT INTO owed_tx_locks (id, hub, keyset, proposal, certificate, signatures,
                    anchor, tx_bytes, txid, amount, start_height, expiry_height, depth,
                    created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT DO NOTHING",
                params![
                    id.as_bytes(),
                    hub,
                    keyset.id(),
                    handed.proposal,
                    handed.certificate,
                    handed.signatures.concat(),
                    handed.anchor,
                    handed.transaction,
                    terms.txid(),
                    sql(amount)?,
                    terms.start(),
                    terms.expiry(),
                    terms.depth(),
                    now(),
                ],
            )?;
            Ok(())
        })?;
        tracing::info!(id = %hex::encode(id.as_bytes()), %url, %amount, "transaction lock accepted");
        self.owed_tx_lock(&id)
    }

    /// Refused unless a contract of the wallet's of graph 20 or later, at
    /// the hub at `url`, claims the lock of `terms` paying `amount` at `tip`
    /// as the guard says, its checkpoint `anchor` being of the chain as the
    /// wallet sees it, and its contracts open until the lock expires at
    /// depth.
    async fn protected_tx(
        &self,
        url: &str,
        keyset: &Keyset,
        anchor: &Checkpoint,
        terms: &TxTerms,
        amount: Msat,
        tip: u32,
    ) -> Result<(), Error> {
        let unprotected = |why: String| {
            Err(Error::Invalid(format!(
                "the transaction lock is unprotected at {url}: {why}"
            )))
        };
        let Some(guard) = self.reveal_guard() else {
            return unprotected("the wallet knows no contract of its own".into());
        };
        let urls = self.hub_urls(url)?;
        let lock = Revealing {
            urls: &urls,
            keyset: *keyset.id(),
            anchor,
            expiry: terms.expiry(),
            depth: terms.depth(),
            tip,
            tx: Some(amount),
        };
        match guard(&lock) {
            Err(e) => return unprotected(format!("its protection is unknown, {e}")),
            Ok(crate::Protection::NoContract) => {
                return unprotected("no contract of graph 20 or later protects notes there".into())
            }
            Ok(crate::Protection::Unclaimable(why)) => return unprotected(why),
            Ok(crate::Protection::Claimable) => {}
        }
        let owed = terms.expiry().saturating_add(terms.depth());
        if let Some(horizon) = self.lock_horizon(url, tip)? {
            if owed > horizon {
                return unprotected(format!(
                    "owed at depth only after block {owed}, when her contracts there are closed \
                     (block {horizon})"
                ));
            }
        }
        let Some(checkpoints) = self.chain_checkpoints() else {
            return Err(Error::Chain(
                "no chain of the wallet's own to check the lock's checkpoint against: tell it \
                 the chain"
                    .into(),
            ));
        };
        let ours = checkpoints(anchor.height()).await.map_err(Error::Chain)?;
        if ours.commitment() != anchor.commitment() {
            return unprotected(format!(
                "its checkpoint, block {}, is not of the chain",
                anchor.height()
            ));
        }
        Ok(())
    }

    /// The transaction locks that pay the wallet, newest first.
    pub fn owed_tx_locks(&self) -> Result<Vec<TxOwed>, Error> {
        self.store.read(|c| {
            let mut stmt =
                c.prepare(&format!("{OWED} ORDER BY o.created_at DESC, o.rowid DESC"))?;
            let rows = stmt.query_map([], owed_of)?;
            rows.map(|row| row?).collect()
        })
    }

    /// The transaction lock `id` that pays the wallet.
    pub fn owed_tx_lock(&self, id: &ProposalId) -> Result<TxOwed, Error> {
        self.store.read(|c| {
            c.query_row(&format!("{OWED} WHERE o.id = ?1"), [id.as_bytes()], owed_of)
                .optional()?
                .ok_or_else(|| Error::UnknownPayment(hex::encode(id.as_bytes())))?
        })
    }

    /// Ask the hub whether the transaction lock `id` that pays the wallet is
    /// decided, and keep its notes if it paid: the lock where it stands now.
    /// Undecided, nothing changes.
    pub async fn follow_owed_tx_lock(&self, id: &str) -> Result<TxOwed, Error> {
        let id = payment_id(id)?;
        let owed = self.owed_tx_lock(&id)?;
        if owed.settled.is_some() {
            return Ok(owed);
        }
        let (hub, url, keyset): (i64, String, [u8; 32]) = self.store.read(|c| {
            Ok(c.query_row(
                "SELECT o.hub, r.url, o.keyset FROM owed_tx_locks o
                 JOIN reach r ON r.hub = o.hub WHERE o.id = ?1",
                [id.as_bytes()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        })?;
        let keysets = self.keysets(hub)?;
        let lookup = |k: &[u8; 32]| keysets.iter().find(|s| s.id() == k);
        let state: licash_api::LockState = self.get(&url, &licash_api::lock_state(&id)).await?;
        let view = state.decode(lookup).map_err(|p| unavailable(&url, p))?;
        if view.proposal.id() != id {
            return Err(unavailable(&url, "it answered with another lock"));
        }
        if state.decision.is_none() && view.settled.is_none() {
            return Ok(owed);
        }
        let Some(decided) = self.decided(&url, &id).await? else {
            return Ok(owed);
        };
        if decided.branch == Settled::Pay {
            let keyset = lookup(&keyset).ok_or_else(|| {
                Error::Invalid("a lock under a keyset its hub no longer has".into())
            })?;
            let issued = Issued {
                issuances: decided.issuances,
            }
            .decode()
            .map_err(|p| unavailable(&url, p))?;
            let ours =
                self.opened_branch(&url, keyset, &view.proposal, Branch::Pay, &issued, None)?;
            match self.keep(
                keyset,
                url.clone(),
                &view.proposal,
                &ours,
                None,
                None,
                false,
            ) {
                Ok(_) | Err(Error::AlreadyReceived) => {}
                Err(e) => return Err(e),
            }
        }
        let branch = match decided.branch {
            Settled::Pay => "pay",
            Settled::Refund => "refund",
        };
        self.store.write(|t| {
            t.execute(
                "UPDATE owed_tx_locks SET settled = ?2 WHERE id = ?1 AND settled IS NULL",
                params![id.as_bytes(), branch],
            )?;
            Ok(())
        })?;
        tracing::info!(id = %hex::encode(id.as_bytes()), %url, branch, "transaction lock decided");
        self.owed_tx_lock(&id)
    }

    /// The branch the hub at `url` issues of the transaction lock `id`:
    /// none if it is not decided yet.
    pub(crate) async fn decided(
        &self,
        url: &str,
        id: &ProposalId,
    ) -> Result<Option<Decided>, Error> {
        match self
            .post::<Decided>(url, &licash_api::lock_decide(id), &serde_json::json!({}))
            .await
        {
            Ok(decided) => Ok(Some(decided)),
            Err(Error::Refused { problem, .. }) if problem.code == Code::Unexpired => Ok(None),
            Err(Error::Refused { problem, .. }) => Err(unavailable(url, problem)),
            Err(e) => Err(e),
        }
    }

    /// Take the transaction lock `id` the wallet made on: certify it, then
    /// keep the branch the hub decided, if it did. The lock where it
    /// stands ([`Wallet::advance_lock`] reaches this for such a lock).
    pub(crate) async fn advance_tx_lock(&self, id: &ProposalId) -> Result<(), Error> {
        type Row = (
            i64,
            String,
            String,
            bool,
            bool,
            Option<String>,
            [u8; 32],
            bool,
        );
        let (hub, url, request, certified, done, abandoned, txid, refused): Row =
            self.store.read(|c| {
                Ok(c.query_row(
                    "SELECT l.hub, r.url, l.request, l.certificate IS NOT NULL, s.id IS NOT NULL,
                        l.abandoned, l.hash, l.refused IS NOT NULL
                     FROM locks l JOIN reach r ON r.hub = l.hub
                     LEFT JOIN lock_settlements s ON s.id = l.id
                     WHERE l.id = ?1",
                    [id.as_bytes()],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )?)
            })?;
        if let Some(reason) = abandoned {
            let id = hex::encode(id.as_bytes());
            return Err(Error::Abandoned { id, reason });
        }
        if done {
            return Ok(());
        }
        let keysets = self.keysets(hub)?;
        let lookup = |id: &[u8; 32]| keysets.iter().find(|k| k.id() == id);
        let request: licash_api::Lock = serde_json::from_str(&request).map_err(invalid)?;
        let (signed, _) = request.decode(lookup).map_err(invalid)?;
        let keyset = lookup(signed.proposal().keyset_id())
            .ok_or_else(|| Error::Invalid("a lock under a keyset its hub no longer has".into()))?;
        if !certified && refused {
            match self
                .void_request(&url, id, &request, keyset, &signed)
                .await?
            {
                Voiding::Voided | Voiding::Waiting => return Ok(()),
                Voiding::Released(reason) => {
                    let id = hex::encode(id.as_bytes());
                    return Err(Error::Abandoned { id, reason });
                }
                Voiding::Certified => {}
            }
        } else if !certified {
            match self
                .post::<licash_api::Locked>(&url, licash_api::LOCK, &request)
                .await
            {
                Ok(locked) => self.keep_certificate(&url, id, keyset, &signed, locked)?,
                Err(Error::Refused { problem, .. }) => {
                    let refused = self
                        .lock_refused(&url, id, &request, keyset, &signed, problem)
                        .await?;
                    return Err(refused);
                }
                Err(e) => return Err(e),
            }
            tracing::info!(id = %hex::encode(id.as_bytes()), %url, "locked on a transaction");
        }
        let state: licash_api::LockState = self.get(&url, &licash_api::lock_state(id)).await?;
        let view = state.decode(lookup).map_err(|p| unavailable(&url, p))?;
        if view.proposal.id() != *id {
            return Err(unavailable(&url, "it answered with another lock"));
        }
        if let Some(anchor) = &view.checkpoint {
            self.store.write(|tx| {
                tx.execute(
                    "UPDATE locks SET tx_anchor = ?2 WHERE id = ?1 AND tx_anchor IS NULL",
                    params![id.as_bytes(), anchor.to_bytes()],
                )?;
                Ok(())
            })?;
        }
        if state.decision.is_none() && view.settled.is_none() {
            return Ok(());
        }
        let Some(decided) = self.decided(&url, id).await? else {
            return Ok(());
        };
        let issued = Issued {
            issuances: decided.issuances,
        };
        let (branch, preimage) = match decided.branch {
            Settled::Pay => (Branch::Pay, Some(txid)),
            Settled::Refund => (Branch::Refund, None),
        };
        self.keep_settlement(&url, keyset, signed.proposal(), (branch, issued, preimage))
    }
}

/// Refused if a branch of `outputs` outputs is more than `info` accepts.
fn most_outputs(info: &Info, outputs: usize) -> Result<(), Error> {
    match outputs <= info.outputs_allowed() {
        true => Ok(()),
        false => Err(Error::Invalid(format!(
            "{outputs} outputs in a branch, the hub takes {} at most",
            info.outputs_allowed()
        ))),
    }
}

const OWED: &str = "SELECT o.id, r.url, o.txid, o.amount, o.start_height, o.expiry_height,
    o.depth, o.settled, o.created_at
    FROM owed_tx_locks o JOIN reach r ON r.hub = o.hub";

fn owed_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Result<TxOwed, Error>> {
    let id: [u8; 32] = r.get(0)?;
    let settled: Option<String> = r.get(7)?;
    let settled = match settled.as_deref() {
        None => None,
        Some("pay") => Some(Settled::Pay),
        Some("refund") => Some(Settled::Refund),
        Some(_) => return Ok(Err(Error::Invalid("a lock settled on no branch".into()))),
    };
    Ok(Ok(TxOwed {
        id: hex::encode(id),
        hub: r.get(1)?,
        txid: r.get(2)?,
        amount: msat(r.get(3)?),
        start: r.get(4)?,
        expiry: r.get(5)?,
        depth: r.get(6)?,
        settled,
        created_at: r.get(8)?,
    }))
}

impl<T: Transport> Wallet<T> {
    /// The expiry of a lock at the hub at `url`, whose terms are `locks`,
    /// of `depth`: `asked` if given, else the latest the hub admits, kept
    /// within the contracts that claim its refund on Bitcoin
    /// ([`Wallet::guard_locks`]): owed at depth by the time they close.
    pub(crate) fn lock_expiry(
        &self,
        url: &str,
        locks: &Locks,
        depth: u32,
        asked: Option<u32>,
    ) -> Result<u32, Error> {
        let latest = locks
            .latest_expiry(depth)
            .map_err(|p| unavailable(url, p))?;
        let expiry = match (self.lock_horizon(url, locks.height)?, asked) {
            (None, expiry) => expiry.unwrap_or(latest),
            (Some(horizon), None) => {
                let fits = latest.min(horizon.saturating_sub(depth));
                if fits <= locks.height {
                    return Err(Error::Invalid(format!(
                        "no lock at {url} can expire, at depth {depth}, by block {horizon}, \
                         when her contracts there are closed: its refund would be unprotected"
                    )));
                }
                fits
            }
            (Some(horizon), Some(expiry)) => {
                if expiry.saturating_add(depth) > horizon {
                    return Err(Error::Invalid(format!(
                        "a lock at {url} expiring at {expiry} is owed its refund at depth \
                         {depth} only after block {horizon}, when her contracts there are \
                         closed: it would be unprotected"
                    )));
                }
                expiry
            }
        };
        if expiry <= locks.height || expiry > latest {
            return Err(Error::Invalid(format!(
                "expiry {expiry} outside what hub {url} admits, {} to {latest}",
                locks.height + 1
            )));
        }
        Ok(expiry)
    }
}
