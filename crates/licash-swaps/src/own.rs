//! Invoices of the provider's own node paid in notes: a client asks the
//! provider to pay, for its lock at a hub ([`Provider::take_invoice`]), an
//! invoice the provider made itself for a receipt ([`crate::receives`]).
//! Paying it over Lightning would route a payment out of the node and back
//! to it: instead the provider takes the client's lock in the HTLCs' stead.
//!
//! It does so only for a receipt at a hub its operator trusts
//! ([`Provider::trust_hub`]), whose lead fits the client's lock: elsewhere
//! the lock would have to outlive the provider's by the hub's window and
//! more, which no hub of a day's window admits. The client's lock must
//! outlive the provider's lock to the receipt's wallet by that lead, and
//! that lock must leave the wallet [`RECEIVE_BLOCKS`] and [`TIP_SLACK`]
//! blocks to claim. A wallet paying the invoice as any other locks for its
//! final CLTV delta and more, which leaves that room.
//!
//! Taking it over, the provider records the payment and a marker under
//! the invoice's hash first (`taking`), then cancels its invoice, so that
//! no HTLC can pay it any more, and reads it back ([`Provider::resolve`]).
//! Canceled, the receipt is the client's lock's (`held`): the receipt's
//! lock to its wallet expires the lead before the client's, and once the
//! wallet claimed it, the preimage it showed claims the client's lock. An
//! HTLC that paid the invoice first keeps it (`released`): the payment in
//! notes is given up, and the client's lock refunded once expired. Every
//! step is recorded before the next, and taken on again after a stop.
//!
//! The markers live in a table of their own, made in the provider's file
//! when it first takes one over: a file without it holds none, and is
//! followed as before. A provider of an older version, opening a file with
//! markers under way, would neither claim nor settle them: drained first
//! (no hub trusted, and [`Provider::open_own_invoices`] none), its file is
//! safe to open with it.

use licash::Msat;
use licash_api::{
    swaps::{self, LightningSwap},
    Problem,
};
use licash_lightning::{HeldState, Node, NodeInfo};
use licash_wallet::Transport;
use lightning_invoice::Bolt11Invoice;
use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    declined, emit, now, store, unavailable, Error, Hold, Notice, Provider, Stage, MIN_ROOM,
    RECEIVE_BLOCKS, RECEIVE_EXPIRY,
};

/// Blocks the node's and the hubs' heights may differ by
/// ([`crate::receives`]).
pub(crate) const TIP_SLACK: u32 = 3;

/// The component the markers are, and its version.
pub(crate) const COMPONENT: &str = "provider_taken";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- Invoices of the provider's own node paid in notes (`crate::own`): the
-- receipt under `hash` is paid by the client's lock `id`, recorded as a
-- Lightning payment in `provider_swaps`. `state` is taking (the invoice
-- not yet known canceled), held (canceled: the lock pays the receipt) or
-- released (an HTLC paid the invoice first).
CREATE TABLE provider_taken (
    hash BLOB PRIMARY KEY CHECK (length(hash) = 32),
    id BLOB NOT NULL UNIQUE CHECK (length(id) = 32),
    state TEXT NOT NULL CHECK (state IN ('taking', 'held', 'released')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
";

/// Where taking an invoice over stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Takeover {
    /// Recorded: its invoice is not yet known canceled.
    Taking,
    /// Its invoice canceled: the client's lock pays the receipt.
    Held,
    /// An HTLC paid the invoice first: the client's lock is not taken.
    Released,
}

impl Takeover {
    fn of(name: &str) -> rusqlite::Result<Self> {
        Ok(match name {
            "taking" => Takeover::Taking,
            "held" => Takeover::Held,
            "released" => Takeover::Released,
            _ => return Err(rusqlite::Error::InvalidQuery),
        })
    }
}

/// A marker: the receipt under `hash`, paid by the client's lock `id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Taken {
    pub hash: [u8; 32],
    pub id: [u8; 32],
    pub state: Takeover,
}

fn kept(c: &Connection) -> Result<bool, Error> {
    Ok(licash_store::component_version(c, COMPONENT)
        .map_err(store::setup)?
        .is_some())
}

fn taken(c: &Connection, column: &str, key: &[u8; 32]) -> Result<Option<Taken>, Error> {
    if !kept(c)? {
        return Ok(None);
    }
    let sql = format!("SELECT hash, id, state FROM provider_taken WHERE {column} = ?1");
    Ok(c.query_row(&sql, [key], |r| {
        Ok(Taken {
            hash: r.get(0)?,
            id: r.get(1)?,
            state: Takeover::of(&r.get::<_, String>(2)?)?,
        })
    })
    .optional()?)
}

/// The marker under the invoice's `hash`, in the file of `c`, if any.
pub(crate) fn by_hash(c: &Connection, hash: &[u8; 32]) -> Result<Option<Taken>, Error> {
    taken(c, "hash", hash)
}

/// The marker of the client's lock `id`, in the file of `c`, if any.
pub(crate) fn by_id(c: &Connection, id: &[u8; 32]) -> Result<Option<Taken>, Error> {
    taken(c, "id", id)
}

/// What the provider checked of a client's lock paying its own invoice.
pub(crate) struct Own<'a> {
    pub key: [u8; 32],
    pub from: &'a str,
    pub invoice: &'a Bolt11Invoice,
    pub text: &'a str,
    pub msat: Msat,
    pub terms: &'a swaps::Lightning,
    pub info: &'a NodeInfo,
    /// Whether the request names locks beside the first, which a payment
    /// in notes does not take.
    pub parts: bool,
}

impl<T: Transport> Provider<T> {
    /// The marker under the invoice's `hash`, if any.
    pub(crate) fn taken(&self, hash: &[u8; 32]) -> Result<Option<Taken>, Error> {
        self.store.read(|c| by_hash(c, hash))
    }

    /// Take the client's lock of `own` in the HTLCs' stead, if its invoice
    /// is one of the provider's receipts: none if not, to be paid as any
    /// other. Declined unless the receipt is open, its hub trusted, its
    /// lead fits the lock, which pays the invoice and the provider's fee,
    /// the provider holds the receipt's amount at its hub, and takes as
    /// many more of the lock's hub's notes.
    pub(crate) async fn take_own(&self, own: &Own<'_>) -> Option<Result<LightningSwap, Problem>> {
        let hash = *own.invoice.payment_hash().as_ref();
        let receipt = match self.receipt(&hash) {
            Ok(receipt) => receipt?,
            Err(e) => return Some(Err(unavailable(e))),
        };
        Some(self.take_receipt(own, hash, receipt).await)
    }

    async fn take_receipt(
        &self,
        own: &Own<'_>,
        hash: [u8; 32],
        receipt: crate::Receipt,
    ) -> Result<LightningSwap, Problem> {
        if own.parts {
            return Err(declined("no invoices paid in notes from several hubs"));
        }
        let node = self.payable_receipt(&receipt, own.text)?;
        let Some(_hold) = Hold::take(&self.busy, own.key) else {
            return Err(unavailable("the payment is under way"));
        };
        let Some(_hold_hash) = Hold::take(&self.busy, hash) else {
            return Err(unavailable("the receipt is under way"));
        };
        let incoming = self.incoming_hashed(own.from, &own.key).await?;
        if incoming.hash != hash {
            return Err(declined("the lock is not under the invoice's hash"));
        }
        let due = own.terms.pays(own.msat);
        if incoming.amount < due {
            return Err(declined(format!(
                "the lock pays {}, the invoice and the fee {due}",
                incoming.amount
            )));
        }
        if incoming.settled.is_some() || incoming.preimage.is_some() {
            return Err(declined("the lock is settled"));
        }
        if incoming.height == 0 {
            return Err(declined(format!("hub {} follows no chain", own.from)));
        }
        let expiry = self
            .own_expiry(
                &receipt.hub,
                incoming.expiry,
                own.info.height.max(incoming.height),
            )
            .map_err(unavailable)?
            .map_err(declined)?;
        self.record_own(
            own,
            &receipt,
            (hash, own.msat, due - own.msat),
            (&incoming, expiry),
        )
        .await?;
        tracing::info!(
            id = %hex::encode(own.key), hash = %hex::encode(hash), from = own.from,
            hub = %receipt.hub, expiry, "own invoice taken in notes"
        );
        // Its invoice canceled now if it can be: else by the receipts'
        // follower, which takes the marker on.
        if let Err(e) = self.resolve(node.as_ref(), &hash).await {
            tracing::warn!(hash = %hex::encode(hash), "own invoice unresolved: {e}");
        }
        drop(_hold_hash);
        drop(_hold);
        self.invoice(&licash::spend::ProposalId::from_bytes(own.key))
            .map_err(unavailable)?
            .ok_or_else(|| unavailable("the payment is not recorded"))
    }

    /// The node of a receipt the provider would take a client's lock of
    /// for, invoice `text`: declined unless the receipt is open, of that
    /// invoice, not expired, and at a hub its operator trusts.
    fn payable_receipt(
        &self,
        receipt: &crate::Receipt,
        text: &str,
    ) -> Result<std::sync::Arc<dyn Node>, Problem> {
        let Some(node) = self.receipt_node() else {
            return Err(declined("the provider takes no receipts now"));
        };
        let same = receipt
            .request
            .as_deref()
            .and_then(|r| r.parse::<Bolt11Invoice>().ok());
        if same.is_none_or(|r| r.to_string() != text) {
            return Err(declined("not the invoice of the receipt under its hash"));
        }
        let open = receipt.state == crate::ReceiptState::Open
            && receipt.lock.is_none()
            && receipt.expiry.is_none();
        if !open {
            return Err(declined("the invoice is paid"));
        }
        let age = u64::try_from(now() - receipt.created_at).unwrap_or(0);
        if age >= RECEIVE_EXPIRY {
            return Err(declined("the invoice expired"));
        }
        if self.trust(&receipt.hub).map_err(unavailable)?.is_none() {
            return Err(declined(format!(
                "the provider pays no invoice of its own to hub {}, which it does not trust",
                receipt.hub
            )));
        }
        Ok(node)
    }

    /// Whether the provider would take a lock at hub `from` paying
    /// `invoice` of `msat`, its text `text`, on `terms`, if it is one of
    /// its receipts': none if not, to be quoted as any other. Nothing is
    /// recorded.
    pub(crate) fn quote_own(
        &self,
        from: &str,
        invoice: &Bolt11Invoice,
        text: &str,
        msat: Msat,
        terms: &swaps::Lightning,
    ) -> Option<Result<swaps::LightningQuoted, Problem>> {
        let hash = *invoice.payment_hash().as_ref();
        let receipt = match self.receipt(&hash) {
            Ok(receipt) => receipt?,
            Err(e) => return Some(Err(unavailable(e))),
        };
        Some((|| {
            self.payable_receipt(&receipt, text)?;
            let due = terms.pays(msat);
            self.admit(from, due)?;
            let free = (self.stock().map_err(unavailable)?.into_iter())
                .find(|s| s.url == receipt.hub)
                .map_or(Msat::ZERO, |s| s.free);
            if free < receipt.amount {
                return Err(declined(
                    "the provider holds too little at the receipt's hub now",
                ));
            }
            Ok(swaps::LightningQuoted {
                amount: due,
                fee: due - msat,
                notes: true,
            })
        })())
    }

    /// The nodes whose invoices it pays in notes, on `terms`: its receipts'
    /// node, if it trusts a hub, for a lock outliving the tip by the
    /// longest lead at a hub it trusts, and the wallet's time to claim.
    pub(crate) async fn own_notes(&self, terms: &swaps::Lightning) -> Vec<swaps::Notes> {
        if self.trusted.is_empty() {
            return Vec::new();
        }
        let Some(node) = self.receipt_node() else {
            return Vec::new();
        };
        let Ok(hubs) = self.wallet.hubs() else {
            return Vec::new();
        };
        let trusted: Vec<(u32, licash::address::Address)> = (hubs.iter())
            .filter_map(|(url, info)| {
                let locks = info.locks.as_ref()?;
                self.trust(url).ok()??;
                Some((self.lead(url, locks).ok()??, info.address))
            })
            .collect();
        let lead = trusted.iter().map(|(lead, _)| *lead).max();
        let (Some(lead), Ok(info)) = (lead, node.info().await) else {
            return Vec::new();
        };
        vec![swaps::Notes {
            node: info.pubkey,
            fee: terms.fee,
            blocks: lead
                .saturating_add(RECEIVE_BLOCKS)
                .saturating_add(TIP_SLACK),
            hubs: trusted.into_iter().map(|(_, address)| address).collect(),
        }]
    }

    /// The expiry of the lock to a receipt's wallet at the hub its wallet
    /// names `hub`, paid by a lock expiring at `incoming`, the higher
    /// height of the node and the lock's hub being `tip`: the lead before,
    /// within what the hub admits, leaving the wallet time to claim. Why
    /// not, if it does not fit.
    fn own_expiry(&self, hub: &str, incoming: u32, tip: u32) -> Result<Result<u32, String>, Error> {
        let hubs = self.wallet.hubs()?;
        let Some(locks) = (hubs.iter())
            .find(|(url, _)| url == hub)
            .and_then(|(_, info)| info.locks.as_ref())
        else {
            return Ok(Err(format!("hub {hub} follows no chain")));
        };
        let Some(lead) = self.lead(hub, locks)? else {
            return Ok(Err(format!("no receipts at hub {hub} now")));
        };
        let latest = locks
            .latest_expiry(locks.min_depth.max(1))
            .map_err(|p| Error::Setup(p.message))?;
        let expiry = incoming.saturating_sub(lead).min(latest);
        let tip = tip.max(locks.height);
        let room = RECEIVE_BLOCKS.saturating_add(TIP_SLACK).max(MIN_ROOM);
        if expiry < tip.saturating_add(room) {
            return Ok(Err(format!(
                "the lock expires at {incoming}: too soon to lock at hub {hub} {lead} blocks \
                 earlier, for its wallet to claim within {room} blocks"
            )));
        }
        Ok(Ok(expiry))
    }

    /// The expiry of the client's lock paying the receipt under `hash`,
    /// which the provider claims before.
    pub(crate) fn own_expiry_from(&self, hash: &[u8; 32]) -> Result<u32, Error> {
        let Some(taken) = self.taken(hash)? else {
            return Ok(0);
        };
        Ok(self.row(&taken.id)?.map_or(0, |row| row.expiry_from))
    }

    /// Record the payment of the receipt by the client's lock, as a
    /// Lightning payment of `amount` and `fee`, and its marker `taking`,
    /// expiring `expiry` at the receipt's hub: if the receipt is still
    /// open, and the provider may yet take as many of the lock's hub's
    /// notes, and holds the receipt's amount at its hub.
    async fn record_own(
        &self,
        own: &Own<'_>,
        receipt: &crate::Receipt,
        (hash, amount, fee): ([u8; 32], Msat, Msat),
        (incoming, expiry): (&licash_wallet::Incoming, u32),
    ) -> Result<(), Problem> {
        let _taking = self.taking.lock().await;
        self.admit(own.from, incoming.amount)?;
        let free = (self.stock().map_err(unavailable)?.into_iter())
            .find(|s| s.url == receipt.hub)
            .map_or(Msat::ZERO, |s| s.free);
        if free < receipt.amount {
            return Err(declined(
                "the provider holds too little at the receipt's hub now",
            ));
        }
        let to = format!(
            "lightning:{}",
            licash_onchain::network(self.wallet.network())
        );
        let notice = Notice::Accepted {
            id: hex::encode(own.key),
            amount,
            fee,
            from: own.from.to_owned(),
            to: to.clone(),
        };
        let node = hex::decode(&own.info.pubkey)
            .map_err(|e| unavailable(format!("the node's key: {e}")))?;
        let payee = own.invoice.get_payee_pub_key().serialize();
        let recorded = self.store.write(|tx| {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(store::setup)?;
            let still = tx
                .prepare(
                    "SELECT 1 FROM provider_receives WHERE hash = ?1 AND state = 'open'
                        AND lock IS NULL AND expiry IS NULL",
                )?
                .exists([hash])?;
            let marked = tx
                .prepare("SELECT 1 FROM provider_taken WHERE hash = ?1 OR id = ?2")?
                .exists(params![hash, own.key])?;
            let swapped = tx
                .prepare("SELECT 1 FROM provider_swaps WHERE hash = ?1 OR id = ?2")?
                .exists(params![hash, own.key])?;
            if !still || marked || swapped {
                return Ok(false);
            }
            let at = now();
            tx.execute(
                "INSERT INTO provider_swaps (id, hash, from_url, to_url, address, amount, fee, paid,
                    expiry_from_height, expiry_height, state, kind, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'accepted', 'lightning', ?11, ?11)",
                params![
                    own.key,
                    hash,
                    own.from,
                    to,
                    payee.as_slice(),
                    store::sql_msat(amount)?,
                    store::sql_msat(fee)?,
                    store::sql_msat(incoming.amount)?,
                    incoming.expiry,
                    expiry,
                    at
                ],
            )?;
            tx.execute(
                "INSERT INTO provider_invoices (id, request, node) VALUES (?1, ?2, ?3)",
                params![own.key, own.text, node],
            )?;
            tx.execute(
                "INSERT INTO provider_taken (hash, id, state, created_at, updated_at)
                 VALUES (?1, ?2, 'taking', ?3, ?3)",
                params![hash, own.key, at],
            )?;
            // Its amount set aside at its hub from now on, as for a receipt
            // paid over Lightning.
            tx.execute(
                "UPDATE provider_receives SET expiry = ?2, updated_at = ?3 WHERE hash = ?1",
                params![hash, expiry, at],
            )?;
            emit(tx, &notice)?;
            Ok(true)
        });
        match recorded {
            Ok(true) => Ok(()),
            Ok(false) => Err(declined(
                "the invoice is paid, or a swap under this hash taken",
            )),
            Err(e) => Err(unavailable(e)),
        }
    }

    /// Settle whether the client's lock pays the receipt under `hash`,
    /// taken over (`taking`): cancel its invoice, unless an HTLC paid it
    /// first. Held once the node shows it canceled, the receipt then to
    /// lock by the expiry recorded; released otherwise, the payment in
    /// notes failed and the receipt's amount no longer set aside for it.
    /// Called with the hash held, and again until settled.
    pub(crate) async fn resolve(
        &self,
        node: &dyn Node,
        hash: &[u8; 32],
    ) -> Result<Takeover, Error> {
        let Some(taken) = self.taken(hash)? else {
            return Ok(Takeover::Released);
        };
        if taken.state != Takeover::Taking {
            return Ok(taken.state);
        }
        let held = node.invoice(*hash).await.map_err(Error::Lightning)?;
        let canceled = match held.map(|h| h.state) {
            // Canceled once the node says so, whether an HTLC came in
            // meanwhile, failed back then, or not: read back otherwise, as
            // a node may forget a canceled invoice at once.
            Some(HeldState::Open) => match node.cancel(*hash).await {
                Ok(()) => true,
                Err(e) => {
                    let held = node.invoice(*hash).await.map_err(Error::Lightning)?;
                    match held.map(|h| h.state) {
                        Some(HeldState::Canceled) => true,
                        // Still open: asked again next time.
                        Some(HeldState::Open) => return Err(Error::Lightning(e)),
                        _ => false,
                    }
                }
            },
            Some(HeldState::Canceled) => true,
            // Paid by an HTLC first, or unknown to the node: its own.
            Some(HeldState::Accepted | HeldState::Settled) | None => false,
        };
        let state = if canceled {
            Takeover::Held
        } else {
            Takeover::Released
        };
        self.store.write(|tx| {
            let at = now();
            let moved = tx.execute(
                "UPDATE provider_taken SET state = ?2, updated_at = ?3
                 WHERE hash = ?1 AND state = 'taking'",
                params![hash, if canceled { "held" } else { "released" }, at],
            )?;
            if moved == 0 {
                return Ok(());
            }
            if !canceled {
                // Nothing was locked by the expiry set aside: the receipt
                // is paid on by its HTLCs' own.
                tx.execute(
                    "UPDATE provider_receives SET expiry = NULL, updated_at = ?2
                     WHERE hash = ?1 AND lock IS NULL",
                    params![hash, at],
                )?;
                let reason = "the invoice was paid over Lightning first";
                let failed = tx.execute(
                    "UPDATE provider_swaps SET state = 'failed', reason = ?2, updated_at = ?3
                     WHERE id = ?1 AND state = 'accepted'",
                    params![taken.id, reason, at],
                )?;
                if failed == 1 {
                    let notice = Notice::Failed {
                        id: hex::encode(taken.id),
                        reason: reason.to_owned(),
                    };
                    emit(tx, &notice)?;
                }
            }
            Ok(())
        })?;
        tracing::info!(hash = %hex::encode(hash), ?state, "own invoice resolved");
        Ok(state)
    }

    /// Take the payment `id` in notes of a receipt on, as the receipt
    /// stands: given up once it was canceled, paid once its wallet showed
    /// the preimage, which then claims the client's lock. Its receipt's
    /// follower moves the receipt; this follows it.
    pub(crate) async fn follow_taken(&self, taken: &Taken) -> Result<(), Error> {
        let Some(row) = self.row(&taken.id)? else {
            return Ok(());
        };
        if row.stage != Stage::Accepted {
            return Ok(());
        }
        if taken.state == Takeover::Released {
            return self.fail(&taken.id, &row, "the invoice was paid over Lightning first");
        }
        if taken.state == Takeover::Taking {
            return Ok(());
        }
        let Some(receipt) = self.receipt(&taken.hash)? else {
            return Ok(());
        };
        match (receipt.state, receipt.preimage()) {
            (_, Some(preimage)) => {
                if licash::spend::lock_hash(&preimage) != row.hash {
                    return Err(Error::Setup("a preimage not of the receipt's hash".into()));
                }
                self.advance(
                    &taken.id,
                    Stage::Accepted,
                    Stage::Paid,
                    Some(&preimage),
                    None,
                )?;
                tracing::info!(id = %hex::encode(taken.id), "own invoice paid in notes");
                let row = self.row(&taken.id)?.expect("recorded");
                self.claim(&taken.id, &row).await
            }
            (crate::ReceiptState::Canceled | crate::ReceiptState::Lost, None) => {
                let why = receipt.reason.as_deref().unwrap_or("canceled");
                self.fail(
                    &taken.id,
                    &row,
                    &format!("the receipt was not paid on: {why}"),
                )
            }
            _ => Ok(()),
        }
    }

    /// Follow every payment in notes of the provider's own invoices under
    /// way, whether its node answers or not. Those that could not move
    /// now, by id and why.
    pub(crate) async fn follow_own_invoices(&self) -> Result<Vec<(String, String)>, Error> {
        let open: Vec<Taken> = self.store.read(|c| {
            if !kept(c)? {
                return Ok(Vec::new());
            }
            let mut stmt = c.prepare(
                "SELECT t.hash, t.id, t.state FROM provider_taken t
                    JOIN provider_swaps s ON s.id = t.id
                 WHERE s.state IN ('accepted', 'paid') ORDER BY t.created_at, t.rowid",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(Taken {
                    hash: r.get(0)?,
                    id: r.get(1)?,
                    state: Takeover::of(&r.get::<_, String>(2)?)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut pending = Vec::new();
        for taken in open {
            let Some(_hold) = Hold::take(&self.busy, taken.id) else {
                continue;
            };
            let followed = match self.row(&taken.id) {
                Ok(Some(row)) if row.stage == Stage::Paid => self.claim(&taken.id, &row).await,
                Ok(_) => self.follow_taken(&taken).await,
                Err(e) => Err(e),
            };
            if let Err(e) = followed {
                tracing::warn!(id = %hex::encode(taken.id), "payment in notes pending: {e}");
                pending.push((hex::encode(taken.id), e.to_string()));
            }
        }
        Ok(pending)
    }

    /// Payments in notes of the provider's own invoices under way: taken
    /// over and not yet settled. An older provider would not take them
    /// on: its operator waits for none before running one.
    pub fn open_own_invoices(&self) -> Result<u64, Error> {
        self.store.read(|c| {
            if !kept(c)? {
                return Ok(0);
            }
            Ok(c.query_row(
                "SELECT count(*) FROM provider_taken t JOIN provider_swaps s ON s.id = t.id
                 WHERE t.state != 'released' AND s.state IN ('accepted', 'paid')",
                [],
                |r| r.get::<_, i64>(0),
            )? as u64)
        })
    }
}
