//! A wallet's bearer notes ([`BearerNote`]): making them, taking them, and
//! watching the ones it made that nobody took yet.
//!
//! # Where the money is
//!
//! A bearer note's notes are held by an ordinary wallet of the note's seed,
//! in a file of its own beside this wallet's (`<file>.bearer/<id>.sqlite`),
//! reaching hubs by this wallet's transport. That file is a cache: this
//! wallet's file keeps the seed, and the text once made, of every bearer
//! note this wallet made or took (the `bearer` component, version
//! [`VERSION`]), so a missing file is made again from them. A file of
//! another version of it lists no bearer notes and writes none for this
//! build. The notes of bearer notes count in no balance: they are limbo
//! until taken.
//!
//! # States of a row
//!
//! - `making`: recorded, its payment maybe made ([`Wallet::make_bearer`]);
//!   [`Wallet::resume_bearers`] finishes it or, if nothing was paid, gives
//!   it up as `failed`.
//! - `pending`: made, its text in the row, in limbo. It stays so for ever
//!   unless its owner recovers it, or somebody takes it: nothing expires and
//!   nothing is ever reclaimed automatically.
//! - `taking`: a sweep into this wallet is under way ([`Wallet::take_bearer`]),
//!   of a note taken from someone, or of one this wallet made, recovered.
//! - `taken`: swept here: "recovered" for one made here, "received" for
//!   another's.
//! - `claimed`: a hub proved somebody else swept it.
//! - `failed`: making it paid nothing, or its notes could not be written as
//!   a bearer note (too large, say, as a hub that refuses to unlink leaves
//!   them linked, and their evidence large): they were never handed out, so
//!   they were swept back to this wallet, the only time money returns
//!   without its owner asking.
//!
//! A bearer note taken twice is [`Error::BearerClaimed`] the second time,
//! whether `taken` or `claimed` the first: it says nothing the owner
//! needs, and no hub is asked.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::PathBuf,
    str::FromStr,
    sync::Mutex,
};

use licash::{
    address::{index, OwnerKeys, REFUND_INDEX},
    amount::Msat,
    claim::Branch,
    crypto::{tagged_hash, Point},
    note::{fewest_notes, Evidence, Note},
    spend::ProposalId,
};
use licash_api::{Code, Payment};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::{
    bearer::{id_of, BearerEntry, BearerGroup},
    codes::{private_dir, stored, sweepable, Lent},
    hub_url, in_lane, insert_note, msat, now, shaping, sql, BearerNote, Error, HubId, Lane,
    Received, State, Transport, Wallet,
};

const COMPONENT: &str = "bearer";
const VERSION: i64 = 1;

/// The most notes a bearer note is made of: what fits its
/// [`crate::bearer::MAX_BYTES`], notes of unlinked evidence.
pub const MOST_NOTES: usize = 40;

const MAKE: &str = "licash/bearer/make";
const SWEEP: &str = "licash/bearer/sweep";

/// No foreign keys, indexes or triggers: nothing an earlier build writing
/// the wallet's tables could ever trip over.
const SCHEMA: &str = "
-- The bearer notes this wallet made or took, by id (a hash of the seed).
CREATE TABLE bearers (
    id BLOB PRIMARY KEY,
    seed BLOB NOT NULL,
    -- 1 made here, 0 taken from someone.
    made INTEGER NOT NULL,
    url TEXT NOT NULL,
    amount INTEGER NOT NULL,
    -- The note's text: money, kept while it may be needed to take it.
    text TEXT,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    checked_at INTEGER,
    settled_at INTEGER,
    reason TEXT
) STRICT;
";

/// Where a bearer note stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BearerState {
    Making,
    Pending,
    Taking,
    Taken,
    Claimed,
    Failed,
}

impl BearerState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Making => "making",
            Self::Pending => "pending",
            Self::Taking => "taking",
            Self::Taken => "taken",
            Self::Claimed => "claimed",
            Self::Failed => "failed",
        }
    }

    fn from_name(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "making" => Self::Making,
            "pending" => Self::Pending,
            "taking" => Self::Taking,
            "taken" => Self::Taken,
            "claimed" => Self::Claimed,
            "failed" => Self::Failed,
            other => return Err(Error::Invalid(format!("a bearer note in state {other}"))),
        })
    }
}

/// A bearer note this wallet made or took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bearer {
    /// A hash of its seed, in hex ([`BearerNote::id`]).
    pub id: String,
    /// Made by this wallet, or taken from someone.
    pub made: bool,
    pub url: String,
    pub amount: Msat,
    pub state: BearerState,
    /// Its text, to hand over (or to show again): only while it is made
    /// and in limbo, as it is money.
    pub text: Option<String>,
    pub created_at: i64,
    /// When a hub was last asked whether it was claimed.
    pub checked_at: Option<i64>,
    /// When it was taken or found claimed, or making it failed.
    pub settled_at: Option<i64>,
    pub reason: Option<String>,
    /// The id of the payment that made it, in the form
    /// [`crate::Sent::id`] has: the one paid under the key of its seed, if
    /// any. Where this wallet's own history shows it, as it left the wallet.
    pub paid: Option<String>,
    /// The id of the payment that swept it into this wallet, in the form
    /// [`Received::id`] has: for a note taken, recovered, or taken back as
    /// it could not be written, once the sweep is done. Read from the
    /// bearer note's own file, a cache: none if that is gone.
    pub swept: Option<String>,
}

/// A bearer note swept into this wallet.
#[derive(Clone, Debug)]
pub struct Taken {
    pub bearer: Bearer,
    /// The payment that brought its notes here: what reached this wallet,
    /// the note's [`Bearer::amount`] less [`Taken::fee`].
    pub received: Received,
}

impl Taken {
    /// What taking it cost: the note's amount less what reached this
    /// wallet, all of it. The hub's fee, and what its notes left over that
    /// could not be swept.
    pub fn fee(&self) -> Msat {
        self.bearer.amount.saturating_sub(self.received.amount)
    }
}

/// What [`Wallet::quote_bearer`] says of making a bearer note, asking no hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BearerQuote {
    /// The hub's URL as the note will be made at, as `make_bearer` resolves it.
    pub url: String,
    /// What making it is charged, on top of its amount.
    pub fee: Msat,
    /// What taking it costs whoever takes it, at this hub's terms now: the
    /// note's amount if that is no more than the fee (taking it is then
    /// refused, nothing can be paid out).
    pub take_fee: Msat,
}

/// What [`Wallet::preview_bearer`] says of a bearer note, asking no hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BearerPreview {
    pub id: String,
    pub amount: Msat,
    pub url: String,
    /// Whether this wallet trusts its hub: it takes none else's.
    pub trusted: bool,
    /// What taking it costs: its `amount` less what reaches this wallet,
    /// the hub's fee and what its notes leave unswept, as the sweep works
    /// it out of the notes and the terms of the hub this wallet holds now
    /// (the whole `amount` if it is worth no more than the fee, which
    /// refuses the taking). None if the hub is not trusted, or the keyset
    /// of the note is not one this wallet knows. A hub that changes its
    /// terms before the note is taken charges what they say then:
    /// [`Taken::fee`] tells.
    pub sweep_fee: Option<Msat>,
    /// Whether this wallet made it: taking it is recovering it.
    pub made_here: bool,
    /// Where it stands, if this wallet knows it.
    pub state: Option<BearerState>,
}

/// What [`Wallet::resume_bearers`] did.
#[derive(Clone, Debug, Default)]
pub struct BearersResumed {
    /// The bearer notes finished, or found given up, where each stands now.
    pub moved: Vec<Bearer>,
    /// Those that could not go on yet, by id, and why: tried again next
    /// time.
    pub failed: Vec<(String, String)>,
}

struct Row {
    id: [u8; 32],
    seed: [u8; 32],
    made: bool,
    url: String,
    amount: Msat,
    text: Option<String>,
    state: BearerState,
    created_at: i64,
    checked_at: Option<i64>,
    settled_at: Option<i64>,
    reason: Option<String>,
}

impl Row {
    fn bearer(self, paid: Option<String>, swept: Option<String>) -> Bearer {
        let limbo = self.made && matches!(self.state, BearerState::Pending | BearerState::Making);
        Bearer {
            id: hex::encode(self.id),
            made: self.made,
            url: self.url,
            amount: self.amount,
            state: self.state,
            text: self.text.filter(|_| limbo),
            created_at: self.created_at,
            checked_at: self.checked_at,
            settled_at: self.settled_at,
            reason: self.reason,
            paid,
            swept,
        }
    }
}

const COLUMNS: &str = "id, seed, made, url, amount, text, state, created_at, checked_at,
    settled_at, reason";

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let (state, seed): (String, Vec<u8>) = (r.get(6)?, r.get(1)?);
    let bad = |e: Error| rusqlite::Error::ToSqlConversionFailure(Box::new(e));
    Ok(Row {
        id: r.get(0)?,
        seed: seed
            .try_into()
            .map_err(|_| bad(Error::Invalid("a bearer seed".into())))?,
        made: r.get(2)?,
        url: r.get(3)?,
        amount: msat(r.get::<_, i64>(4)?),
        text: r.get(5)?,
        state: BearerState::from_name(&state).map_err(bad)?,
        created_at: r.get(7)?,
        checked_at: r.get(8)?,
        settled_at: r.get(9)?,
        reason: r.get(10)?,
    })
}

/// What taking a bearer note costs its taker, who holds `holding` alone
/// under the terms `info` of its hub: what the sweep pays ([`sweepable`]),
/// asking no keeping (the sweep is a plain payment,
/// [`Wallet::plain_send_fee`]). What is left of the notes after it.
fn taking_cost(holding: shaping::Holding, info: &licash_api::Info) -> Msat {
    let available = (holding.notes.iter()).fold(Msat::ZERO, |sum, n| sum.saturating_add(n.denom));
    let spending = info.fees.spending();
    let paid = sweepable(available, |amount| {
        let plan = shaping::plan_payment(&holding, amount, &info.fees, &spending);
        plan.ok().map(|(_, plan)| plan.selection.fee)
    });
    available.saturating_sub(paid.unwrap_or(Msat::ZERO))
}

/// A bearer note being made or taken, marked so until dropped.
struct Busy<'a>(&'a Mutex<BTreeSet<[u8; 32]>>, [u8; 32]);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

impl<T: Transport> Wallet<T> {
    /// A new bearer note of `amount` at the hub at `url`, which this
    /// wallet trusts: the money, paid to a throwaway address, unlinked and
    /// written as text ([`Bearer::text`], [`BearerNote`]) that whoever
    /// holds may take. It has no expiry and no cap: it stays in limbo until
    /// someone takes it, and this wallet may recover it
    /// ([`Wallet::recover_bearer`]) at any time it chooses.
    ///
    /// Refused, nothing paid, as [`Wallet::quote_bearer`] refuses it: if it
    /// is more than `MOST_NOTES` notes. There is no least amount: a note
    /// worth no more than its take fee ([`BearerQuote::take_fee`]) is
    /// made, and refused when taken, nothing can be paid out of it. What it
    /// is charged is what that quotes. Refused after paying,
    /// its money swept back, if the notes cannot be written as a note
    /// (see [`BearerState::Failed`]). Recorded before any
    /// payment is made: stopped midway, [`Wallet::resume_bearers`] finishes
    /// it or finds nothing was paid.
    pub async fn make_bearer(&self, url: &str, amount: Msat) -> Result<Bearer, Error> {
        let BearerQuote { url, .. } = self.quote_bearer(url, amount)?;
        let mut seed = [0; 32];
        OsRng.fill_bytes(&mut seed);
        let id = id_of(&seed);
        let _busy = self.busy(id)?;
        self.store.write(|tx| {
            if !writable(tx)? {
                return Err(Error::Invalid(
                    "bearer notes, the wallet's file keeping them as a later version does".into(),
                ));
            }
            tx.execute(
                "INSERT INTO bearers (id, seed, made, url, amount, state, created_at)
                 VALUES (?1, ?2, 1, ?3, ?4, 'making', ?5)",
                params![id, seed, url, sql(amount)?, now()],
            )?;
            Ok(())
        })?;
        let payee = OwnerKeys::from_seed(&seed)?.address();
        let paid = pay_keyed(self, &url, MAKE, &seed, |key| {
            self.send_once(&url, &payee, amount, None, Some(key), None, None)
        })
        .await;
        let payment = match paid {
            Ok(payment) => payment,
            Err(e) => {
                // Nothing recorded as sent: nothing is owed, nor to resume.
                if matches!(keyed(self, MAKE, &seed), Ok(Keyed::Unpaid(_))) {
                    self.settle(&id, BearerState::Failed, Some(&e.to_string()))?;
                }
                return Err(e);
            }
        };
        let row = self.row(&id)?;
        let row = row.ok_or_else(|| Error::Setup("a bearer note recorded, then gone".into()))?;
        let made = self.open_made(&row, &payment).await?;
        match made.state {
            BearerState::Failed => Err(Error::Invalid(format!(
                "the bearer note {}",
                made.reason.unwrap_or_default()
            ))),
            _ => Ok(made),
        }
    }

    /// What making a bearer note of `amount` at the hub at `url` costs, as
    /// [`Wallet::make_bearer`] will charge it, asking no hub: the same
    /// hub, agreed fees and payment plan (the wallet's usual tidying of
    /// its notes included). Exact unless the wallet's notes change before
    /// it is made (another payment) or the hub's agreed fees do.
    ///
    /// Refused as `make_bearer` refuses it, with [`Error::Insufficient`]
    /// when the wallet cannot pay it. No amount is too small.
    pub fn quote_bearer(&self, url: &str, amount: Msat) -> Result<BearerQuote, Error> {
        if amount.is_zero() {
            return Err(Error::Invalid("nothing to make a bearer note of".into()));
        }
        let asked = hub_url(url)?;
        let (_, info) = self.hub(&asked)?;
        let (url, info) = self
            .hubs()?
            .into_iter()
            .find(|(_, i)| HubId::of(&i.address) == HubId::of(&info.address))
            .ok_or(Error::UnknownHub(asked))?;
        crate::code::location(self.network, &url)
            .ok_or_else(|| Error::Invalid(format!("a hub URL no bearer note can write: {url}")))?;
        if fewest_notes(amount) > MOST_NOTES {
            return Err(Error::Invalid(format!(
                "a bearer note of more than {MOST_NOTES} notes: a rounder amount"
            )));
        }
        // As `send_once` charges a plain payment.
        let (hub, _) = self.hub(&url)?;
        let fees = self.agreed_fees(hub, &url, &info)?;
        let (keyset, plan) = self.payment_plan(hub, amount, &fees, &fees.spending())?;
        let notes = crate::denominations(&keyset, amount)?
            .into_iter()
            .zip(0u8..)
            .map(|(denom, i)| shaping::HeldNote {
                denom,
                y: [i; 33],
                keyset: *keyset.id(),
                unlinked: true,
                free: true,
            })
            .collect();
        let holding = shaping::Holding {
            keysets: self.keysets(hub)?,
            notes,
            // The note's seed is not drawn yet: its taker's noise is not
            // known, and only moves how its notes are tidied.
            shaping: [0; 32],
            agreed: None,
            renew_limit: crate::RENEW_PPM,
        };
        let take_fee = taking_cost(holding, &info);
        Ok(BearerQuote {
            url,
            fee: plan.selection.fee,
            take_fee,
        })
    }

    /// Take `note`, handed over: sweep its notes into this wallet, paid as
    /// a plain payment to this wallet's address, less the hub's fee on
    /// spending (never what it asks to keep a payment in an inbox). For a
    /// note this wallet made, that is recovering it, as
    /// [`Wallet::recover_bearer`] does.
    ///
    /// The hub must be one this wallet trusts, else
    /// [`Error::UnknownHub`]: its owner adds it ([`Wallet::add_hub`]) if
    /// they trust it, and takes the note again. Each note is verified
    /// offline before anything is recorded or asked. A note whose notes a
    /// hub shows spent elsewhere is [`Error::BearerClaimed`], as is one
    /// this wallet took, or found claimed, before.
    ///
    /// Recorded before the sweep, which is paid once, under a key of the
    /// note's seed: stopped midway, [`Wallet::resume_bearers`] finishes it.
    /// The hub learns that the notes it is asked about belong together,
    /// which they did when they were paid to one address.
    pub async fn take_bearer(&self, note: &BearerNote) -> Result<Taken, Error> {
        note.check(self.network)?;
        let id = note.id();
        let _busy = self.busy(id)?;
        let url = self.trusted_hub(note)?;
        // Verified offline against a keyset this wallet knows, if it does,
        // before anything is recorded: a damaged note is refused untaken.
        let (hub, _) = self.hub(&url)?;
        if let Some(keyset) = self.keysets(hub)?.iter().find(|k| k.id() == note.keyset()) {
            note.notes(keyset)?;
        }
        let made = self.record_taking(note, &url)?;
        self.finish_taking(note, &url, made).await
    }

    /// Recover the bearer note `id` (in hex) this wallet made: take it
    /// back, as [`Wallet::take_bearer`] takes it. Never done by itself.
    pub async fn recover_bearer(&self, id: &str) -> Result<Taken, Error> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(id, &mut bytes)
            .map_err(|_| Error::Invalid(format!("not a bearer note's id: {id}")))?;
        let row = self.row(&bytes)?;
        let row = row.ok_or_else(|| Error::Invalid(format!("no bearer note {id}")))?;
        match (row.made, row.state) {
            (false, _) => Err(Error::Invalid("a bearer note made by someone else".into())),
            (_, BearerState::Taken | BearerState::Claimed) => Err(Error::BearerClaimed),
            (_, BearerState::Pending | BearerState::Taking) => {
                let text = row.text.as_deref().unwrap_or_default();
                self.take_bearer(&BearerNote::from_str(text)?).await
            }
            (_, state) => Err(Error::Invalid(format!("a bearer note {}", state.name()))),
        }
    }

    /// The bearer notes this wallet made or took, newest first.
    pub fn bearers(&self) -> Result<Vec<Bearer>, Error> {
        self.rows()?
            .into_iter()
            .map(|row| self.bearer(row))
            .collect()
    }

    /// Ask the hub of each bearer note made here and in limbo whether it
    /// was claimed: one that was is `claimed`. Never sweeps: nothing is
    /// reclaimed by looking. A hub that does not answer leaves its notes in
    /// limbo, as they were. Asking tells a hub that the notes asked about
    /// belong together.
    pub async fn check_bearers(&self) -> Result<Vec<Bearer>, Error> {
        for row in self.rows()? {
            if !(row.made && row.state == BearerState::Pending) {
                continue;
            }
            let Ok(_busy) = self.busy(row.id) else {
                continue;
            };
            if let Err(e) = self.check_one(&row).await {
                tracing::info!(id = %hex::encode(row.id), "a bearer note not checked: {e}");
            }
        }
        self.bearers()
    }

    /// Finish the bearer notes left `making` (paid, and opened if so;
    /// else given up) and `taking` (the sweep finished and received). A
    /// note in limbo is left as it is.
    pub async fn resume_bearers(&self) -> Result<BearersResumed, Error> {
        let mut resumed = BearersResumed::default();
        for row in self.rows()? {
            if !matches!(row.state, BearerState::Making | BearerState::Taking) {
                continue;
            }
            let Ok(_busy) = self.busy(row.id) else {
                continue;
            };
            let id = row.id;
            let moved = match row.state {
                BearerState::Making => self.finish_making(&row).await.map(drop),
                _ => self.resume_taking(&row).await.map(drop),
            };
            match moved {
                Ok(_) | Err(Error::BearerClaimed) => {
                    if let Some(row) = self.row(&id)? {
                        resumed.moved.push(self.bearer(row)?);
                    }
                }
                Err(e) => resumed.failed.push((hex::encode(id), e.to_string())),
            }
        }
        Ok(resumed)
    }

    /// What `note` is to this wallet, asking no hub.
    pub fn preview_bearer(&self, note: &BearerNote) -> Result<BearerPreview, Error> {
        note.check(self.network)?;
        let hub = self
            .hubs()?
            .into_iter()
            .find(|(_, i)| HubId::of(&i.address) == note.hub());
        let row = self.row(&note.id())?;
        Ok(BearerPreview {
            id: hex::encode(note.id()),
            amount: note.amount(),
            url: note.url(),
            trusted: hub.is_some(),
            sweep_fee: hub.and_then(|(url, info)| self.taking_costs(note, &url, &info)),
            made_here: row.as_ref().is_some_and(|r| r.made),
            state: row.map(|r| r.state),
        })
    }

    /// What taking `note` costs under the terms `info` of its hub at `url`:
    /// what the sweep of the bearer wallet will pay, worked out of the
    /// note's own notes by the same plan ([`sweepable`]). None if the
    /// keyset of the note is not known, or the note is damaged.
    fn taking_costs(&self, note: &BearerNote, url: &str, info: &licash_api::Info) -> Option<Msat> {
        let (hub, _) = self.hub(url).ok()?;
        let keysets = self.keysets(hub).ok()?;
        let keyset = keysets.iter().find(|k| k.id() == note.keyset())?;
        let mut held = Vec::new();
        for (_, _, _, n) in note.notes(keyset).ok()? {
            held.push(shaping::HeldNote {
                denom: n.message().denomination(),
                y: n.message().identifier().ok()?.0,
                keyset: *keyset.id(),
                unlinked: matches!(n.evidence(), Evidence::Unlinked(_)),
                free: true,
            });
        }
        let shaping = crate::code::CodeKeys::from_seed(note.seed(), self.network)
            .ok()?
            .shaping;
        // As the bearer wallet of the note holds it: it alone, its terms
        // those of `info`, no ceilings.
        Some(taking_cost(
            shaping::Holding {
                keysets,
                notes: held,
                shaping,
                agreed: None,
                renew_limit: crate::RENEW_PPM,
            },
            info,
        ))
    }

    /// `row` as a [`Bearer`], with the payments that made it and swept it,
    /// as the keys of its seed find them. Nothing is recorded for them.
    fn bearer(&self, row: Row) -> Result<Bearer, Error> {
        let paid = if row.made {
            let mut found = None;
            for attempt in 0..ATTEMPTS {
                let key = attempt_key(MAKE, &row.seed, attempt);
                let Some(sent) = self.sent_by_key(&key)? else {
                    break;
                };
                // A payment given up stays the one, if none other was made.
                let abandoned = matches!(sent.state, State::Abandoned(_));
                found = Some(sent.id);
                if !abandoned {
                    break;
                }
            }
            found
        } else {
            None
        };
        let swept = match row.state {
            BearerState::Taking | BearerState::Taken | BearerState::Failed => {
                self.swept_by(&row.seed)
            }
            _ => None,
        };
        Ok(row.bearer(paid, swept))
    }

    /// The id of the sweep of the bearer note of `seed` that its wallet,
    /// if still kept, finished: read as it is, which a sweep still under
    /// way is not.
    fn swept_by(&self, seed: &[u8; 32]) -> Option<String> {
        let found = (|| {
            let path = self.bearer_path(seed);
            let Some(conn) =
                licash_store::inspect(&path, licash_store::Kind::Wallet).map_err(stored)?
            else {
                return Ok::<_, Error>(None);
            };
            for attempt in 0..ATTEMPTS {
                let key = attempt_key(SWEEP, seed, attempt);
                let id: Option<[u8; 32]> = conn
                    .query_row(
                        "SELECT id FROM sends
                         WHERE key = ?1 AND done_at IS NOT NULL AND abandoned IS NULL",
                        [key],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(id) = id {
                    return Ok(Some(hex::encode(id)));
                }
            }
            Ok(None)
        })();
        found.unwrap_or_else(|e| {
            tracing::info!("a bearer note's sweep not read: {e}");
            None
        })
    }

    fn busy(&self, id: [u8; 32]) -> Result<Busy<'_>, Error> {
        if !self.bearing.lock().unwrap().insert(id) {
            return Err(Error::Invalid(
                "this bearer note is being made or taken now".into(),
            ));
        }
        Ok(Busy(&self.bearing, id))
    }

    /// The URL of the hub this wallet trusts that `note` is of.
    fn trusted_hub(&self, note: &BearerNote) -> Result<String, Error> {
        let hubs = self.hubs()?;
        let found = hubs
            .into_iter()
            .find(|(_, i)| HubId::of(&i.address) == note.hub());
        found
            .map(|(url, _)| url)
            .ok_or_else(|| Error::UnknownHub(note.url()))
    }

    /// Record that `note` is being taken, before anything else is done:
    /// whether this wallet made it.
    fn record_taking(&self, note: &BearerNote, url: &str) -> Result<bool, Error> {
        let (id, text) = (note.id(), note.to_string());
        self.store.write(|tx| {
            if !writable(tx)? {
                return Err(Error::Invalid(
                    "bearer notes, the wallet's file keeping them as a later version does".into(),
                ));
            }
            let kept: Option<(bool, String)> = tx
                .query_row("SELECT made, state FROM bearers WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let made = match kept {
                Some((_, state)) if matches!(state.as_str(), "taken" | "claimed") => {
                    return Err(Error::BearerClaimed)
                }
                Some((_, state)) if state == "making" => {
                    return Err(Error::Invalid(
                        "this bearer note is still being made: resume it first".into(),
                    ))
                }
                Some((made, _)) => {
                    tx.execute(
                        "UPDATE bearers SET state = 'taking', text = ?2, reason = NULL
                         WHERE id = ?1",
                        params![id, text],
                    )?;
                    made
                }
                None => {
                    tx.execute(
                        "INSERT INTO bearers (id, seed, made, url, amount, text, state, created_at)
                         VALUES (?1, ?2, 0, ?3, ?4, ?5, 'taking', ?6)",
                        params![id, note.seed(), url, sql(note.amount())?, text, now()],
                    )?;
                    false
                }
            };
            Ok(made)
        })
    }

    async fn resume_taking(&self, row: &Row) -> Result<Taken, Error> {
        let text = row.text.as_deref().unwrap_or_default();
        let note = BearerNote::from_str(text)?;
        let url = self.trusted_hub(&note)?;
        self.finish_taking(&note, &url, row.made).await
    }

    /// Sweep `note`, recorded `taking`, into this wallet, from where it
    /// stands.
    async fn finish_taking(
        &self,
        note: &BearerNote,
        url: &str,
        made: bool,
    ) -> Result<Taken, Error> {
        let id = note.id();
        let seed = note.seed();
        let (wallet, ys) = self.open_bearer(note, url).await?;
        // A sweep under way, finished first: its notes held until done.
        in_lane(Lane::Fresh, wallet.resume()).await?;
        let payment = match keyed(&wallet, SWEEP, seed)? {
            Keyed::Paid(payment) => payment,
            Keyed::Under(id) => {
                let reason = "under way".into();
                return Err(Error::Pending { id, reason });
            }
            Keyed::Unpaid(_) => {
                in_lane(Lane::Fresh, wallet.check()).await?;
                if left(&wallet, &ys)? == 0 {
                    return self.claimed(&id);
                }
                let swept = self.sweep(&wallet, url, seed).await;
                let swept = match swept {
                    Ok(None) => return self.unworthy(&id, made),
                    Ok(Some(payment)) => Ok(payment),
                    Err(e) => Err(e),
                };
                match swept {
                    Ok(payment) => payment,
                    Err(e @ Error::Refused { .. }) => {
                        // A note spent elsewhere meanwhile, maybe.
                        if let Err(e) = in_lane(Lane::Fresh, wallet.check()).await {
                            tracing::info!("bearer notes not checked again: {e}");
                        }
                        if matches!(&e, Error::Refused { problem, .. } if problem.code == Code::Spent)
                            && left(&wallet, &ys)? == 0
                        {
                            return self.claimed(&id);
                        }
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        // A sweep made by an earlier version was kept at the hub's inbox
        // too: this payment is the same either way, and taken once.
        let received = self.receive_once(&payment)?;
        self.settle(&id, BearerState::Taken, None)?;
        let bearer = self.row(&id)?;
        let bearer = bearer.ok_or_else(|| Error::Setup("a bearer note taken, then gone".into()))?;
        let bearer = self.bearer(bearer)?;
        Ok(Taken { bearer, received })
    }

    /// Pay what `wallet`, the bearer wallet of `seed`, holds at the hub at
    /// `url` to this wallet's own address, less the hub's fee: once,
    /// under a key of the seed ([`pay_keyed`]). None if it holds no more
    /// than the fee.
    async fn sweep(
        &self,
        wallet: &Wallet<Lent<'_, T>>,
        url: &str,
        seed: &[u8; 32],
    ) -> Result<Option<Payment>, Error> {
        if let Keyed::Paid(payment) = keyed(wallet, SWEEP, seed)? {
            return Ok(Some(payment));
        }
        let available = (wallet.balance()?.into_iter())
            .find(|b| b.hub == url)
            .map_or(Msat::ZERO, |b| b.available);
        let Some(amount) = sweepable(available, |a| wallet.plain_send_fee(url, a).ok()) else {
            return Ok(None);
        };
        // A plain payment to this wallet's address, handed straight to it
        // here: no inbox kept at the hub, so none of what it asks for that.
        let me = self.address();
        let swept = pay_keyed(wallet, url, SWEEP, seed, |key| {
            let paid = wallet.send_once(url, &me, amount, None, Some(key), None, None);
            in_lane(Lane::Fresh, paid)
        })
        .await?;
        Ok(Some(swept))
    }

    /// `id` found claimed.
    fn claimed(&self, id: &[u8; 32]) -> Result<Taken, Error> {
        self.settle(id, BearerState::Claimed, Some("swept by another"))?;
        Err(Error::BearerClaimed)
    }

    /// `id`, worth less than its hub's fee to sweep: back to where it
    /// stood before it was taken (none, for one taken from someone).
    fn unworthy(&self, id: &[u8; 32], made: bool) -> Result<Taken, Error> {
        self.store.write(|tx| {
            if made {
                tx.execute("UPDATE bearers SET state = 'pending' WHERE id = ?1", [id])?;
            } else {
                tx.execute("DELETE FROM bearers WHERE id = ?1", [id])?;
            }
            Ok(())
        })?;
        Err(Error::Invalid(
            "this bearer note is worth less than its hub's fee to take it".into(),
        ))
    }

    async fn check_one(&self, row: &Row) -> Result<(), Error> {
        let note = BearerNote::from_str(row.text.as_deref().unwrap_or_default())?;
        let url = self.trusted_hub(&note)?;
        let (wallet, ys) = self.open_bearer(&note, &url).await?;
        in_lane(Lane::Fresh, wallet.check()).await?;
        if left(&wallet, &ys)? == 0 {
            self.settle(&row.id, BearerState::Claimed, Some("swept by another"))?;
        }
        self.store.write(|tx| {
            tx.execute(
                "UPDATE bearers SET checked_at = ?2 WHERE id = ?1",
                params![row.id, now()],
            )?;
            Ok(())
        })
    }

    /// Finish making the bearer note of `row`, `making`, from where it
    /// stands: opened if paid, else given up.
    async fn finish_making(&self, row: &Row) -> Result<Bearer, Error> {
        let seed = &row.seed;
        let mut found = keyed(self, MAKE, seed)?;
        if let Keyed::Under(id) = found {
            self.resume().await?;
            found = keyed(self, MAKE, seed)?;
            if matches!(found, Keyed::Under(_)) {
                let reason = "under way".into();
                return Err(Error::Pending { id, reason });
            }
        }
        match found {
            Keyed::Paid(payment) => self.open_made(row, &payment).await,
            _ => {
                self.settle(&row.id, BearerState::Failed, Some("nothing was paid"))?;
                let row = self.row(&row.id)?;
                let row =
                    row.ok_or_else(|| Error::Setup("a bearer note given up, then gone".into()))?;
                self.bearer(row)
            }
        }
    }

    /// Open `payment` of the bearer note `row` in its wallet, unlink its
    /// notes if its hub does, and write it as text: `pending`.
    async fn open_made(&self, row: &Row, payment: &Payment) -> Result<Bearer, Error> {
        let wallet = self.bearer_wallet(&row.seed)?;
        self.ensure_hub(&wallet, &row.url).await?;
        match wallet.receive(payment) {
            Ok(_) | Err(Error::AlreadyReceived) => {}
            Err(e) => return Err(e),
        }
        // A hub that does not answer leaves the note `making`, to be
        // finished; one that refuses to unlink leaves the notes linked.
        in_lane(Lane::Fresh, wallet.unlink()).await?;
        // A sweep begun means the notes were found unwritable before.
        let written = match keyed(&wallet, SWEEP, &row.seed)? {
            Keyed::Unpaid(_) => self.written(row, &wallet),
            _ => Err(Error::Invalid("taken back already".into())),
        };
        let note = match written {
            Ok(note) => note,
            Err(Error::Invalid(why)) => return self.take_back(row, &wallet, &why).await,
            Err(e) => return Err(e),
        };
        let text = note.to_string();
        self.store.write(|tx| {
            tx.execute(
                "UPDATE bearers SET state = 'pending', text = ?2, reason = NULL WHERE id = ?1",
                params![row.id, text],
            )?;
            Ok(())
        })?;
        let row = self.row(&row.id)?;
        let row = row.ok_or_else(|| Error::Setup("a bearer note made, then gone".into()))?;
        self.bearer(row)
    }

    /// The notes of `row`, `making`, cannot be written as a bearer note,
    /// `why`, and were never handed out: sweep them back to this wallet, as
    /// recovering a note does, and end `failed`. The only time money
    /// returns without its owner asking.
    async fn take_back(
        &self,
        row: &Row,
        wallet: &Wallet<Lent<'_, T>>,
        why: &str,
    ) -> Result<Bearer, Error> {
        in_lane(Lane::Fresh, wallet.resume()).await?;
        let payment = self.sweep(wallet, &row.url, &row.seed).await?;
        let why = why.trim_start_matches("not a bearer note: ");
        let reason = match payment {
            Some(payment) => {
                self.receive_once(&payment)?;
                format!("could not be written as a bearer note ({why}): taken back")
            }
            None => format!("could not be written as a bearer note ({why}), and is worth less than its hub's fee to take back"),
        };
        self.settle(&row.id, BearerState::Failed, Some(&reason))?;
        let row = self.row(&row.id)?;
        let row = row.ok_or_else(|| Error::Setup("a bearer note given up, then gone".into()))?;
        self.bearer(row)
    }

    /// The bearer note of what `wallet` holds unspent: [`Error::Invalid`]
    /// if it cannot be written, whatever is tried again.
    fn written(&self, row: &Row, wallet: &Wallet<Lent<'_, T>>) -> Result<BearerNote, Error> {
        let (hub, info) = wallet.hub(&row.url)?;
        let keysets = wallet.keysets(hub)?;
        type Held = ([u8; 32], Vec<u8>, [u8; 32], [u8; 33], i64, u32);
        let held: Vec<Held> = wallet.store.read(|c| {
            let mut stmt = c.prepare(
                "SELECT keyset, note, proposal, ephemeral, branch, position FROM notes
                 WHERE spent_by IS NULL AND gone_at IS NULL
                 ORDER BY proposal, branch, position",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        let mut keyset_id = None;
        let mut groups: BTreeMap<[u8; 32], (Point, Vec<BearerEntry>)> = BTreeMap::new();
        for (id, bytes, proposal, ephemeral, branch, position) in held {
            if *keyset_id.get_or_insert(id) != id {
                return Err(Error::Invalid("a payment of notes of two keysets".into()));
            }
            let keyset = keysets.iter().find(|k| *k.id() == id);
            let keyset = keyset.ok_or_else(|| Error::Invalid("a note of no keyset".into()))?;
            let note = Note::from_bytes(keyset, &bytes)?;
            let branch = if branch == 0 {
                Branch::Pay
            } else {
                Branch::Refund
            };
            let entry = BearerEntry {
                index: index(branch, position as usize)?,
                denomination: note.message().denomination(),
                tail: note.to_compact_bytes(),
            };
            groups
                .entry(proposal)
                .or_insert_with(|| (Point(ephemeral), Vec::new()))
                .1
                .push(entry);
        }
        let keyset_id =
            keyset_id.ok_or_else(|| Error::Setup("a bearer note's notes gone".into()))?;
        let groups = groups
            .into_iter()
            .map(|(proposal, (ephemeral, entries))| BearerGroup {
                proposal: ProposalId::from_bytes(proposal),
                ephemeral,
                entries,
            })
            .collect();
        let hub = HubId::of(&info.address);
        BearerNote::new(self.network, row.seed, &row.url, hub, keyset_id, groups)
    }

    /// The wallet of the bearer note of `seed`, reaching hubs by this
    /// wallet's transport: made if missing.
    fn bearer_wallet(&self, seed: &[u8; 32]) -> Result<Wallet<Lent<'_, T>>, Error> {
        let path = self.bearer_path(seed);
        if licash_store::exists(&path) {
            return Wallet::open_with_seed(&path, seed, Lent(&self.transport));
        }
        if let Some(dir) = path.parent() {
            private_dir(dir)?;
        }
        Wallet::create_without_seed(&path, seed, self.network, Lent(&self.transport))
    }

    /// Where the wallet of the bearer note of `seed` is kept.
    fn bearer_path(&self, seed: &[u8; 32]) -> PathBuf {
        let mut dir = self.store.path().as_os_str().to_owned();
        dir.push(".bearer");
        PathBuf::from(dir).join(format!("{}.sqlite", hex::encode(id_of(seed))))
    }

    /// `wallet` trusting the hub at `url`, learned if it did not.
    async fn ensure_hub(&self, wallet: &Wallet<Lent<'_, T>>, url: &str) -> Result<(), Error> {
        if !wallet.hubs()?.iter().any(|(u, _)| u == url) {
            in_lane(Lane::Fresh, wallet.add_trusted_hub(url)).await?;
        }
        Ok(())
    }

    /// The wallet of `note`, its notes verified against the keyset of its
    /// hub at `url` and held, if they were not: and their identifiers.
    async fn open_bearer(
        &self,
        note: &BearerNote,
        url: &str,
    ) -> Result<(Wallet<Lent<'_, T>>, Vec<[u8; 33]>), Error> {
        let wallet = self.bearer_wallet(note.seed())?;
        self.ensure_hub(&wallet, url).await?;
        let keyset = |wallet: &Wallet<Lent<'_, T>>| {
            let (hub, _) = wallet.hub(url)?;
            Ok::<_, Error>(
                wallet
                    .keysets(hub)?
                    .into_iter()
                    .find(|k| k.id() == note.keyset()),
            )
        };
        let keyset = match keyset(&wallet)? {
            Some(keyset) => keyset,
            None => {
                // Learned again: a keyset the hub made since.
                in_lane(Lane::Fresh, wallet.add_trusted_hub(url)).await?;
                keyset(&wallet)?.ok_or_else(|| {
                    Error::Invalid("a bearer note of a keyset its hub does not have".into())
                })?
            }
        };
        let notes = note.notes(&keyset)?;
        let mut ys = Vec::new();
        wallet.store.write(|tx| {
            for (index, proposal, ephemeral, held) in &notes {
                let refund = index & REFUND_INDEX != 0;
                let branch = if refund { Branch::Refund } else { Branch::Pay };
                let position = index & !REFUND_INDEX;
                let y = held.message().identifier()?.0;
                ys.push(y);
                if insert_note(tx, &keyset, held, proposal, ephemeral, branch, position)?
                    && matches!(held.evidence(), Evidence::Unlinked(_))
                {
                    tx.execute("UPDATE notes SET unlinked = 1 WHERE y = ?1", [y])?;
                }
            }
            Ok(())
        })?;
        Ok((wallet, ys))
    }

    fn row(&self, id: &[u8; 32]) -> Result<Option<Row>, Error> {
        self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(None);
            }
            let sql = format!("SELECT {COLUMNS} FROM bearers WHERE id = ?1");
            Ok(c.query_row(&sql, [id], row_of).optional()?)
        })
    }

    fn rows(&self) -> Result<Vec<Row>, Error> {
        self.store.read(|c| {
            if component_version(c)? != Some(VERSION) {
                return Ok(Vec::new());
            }
            let sql = format!("SELECT {COLUMNS} FROM bearers ORDER BY created_at DESC, rowid DESC");
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map([], row_of)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// `id` in its last state `state`: its text no more needed.
    fn settle(&self, id: &[u8; 32], state: BearerState, reason: Option<&str>) -> Result<(), Error> {
        self.store.write(|tx| {
            tx.execute(
                "UPDATE bearers SET state = ?2, reason = ?3, settled_at = ?4, text = NULL
                 WHERE id = ?1",
                params![id, state.name(), reason, now()],
            )?;
            Ok(())
        })
    }
}

/// How many of the notes `ys` `wallet` holds unspent.
fn left<U: Transport>(wallet: &Wallet<U>, ys: &[[u8; 33]]) -> Result<usize, Error> {
    wallet.store.read(|c| {
        let mut left = 0;
        for y in ys {
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM notes WHERE y = ?1 AND spent_by IS NULL AND gone_at IS NULL",
                [y],
                |r| r.get(0),
            )?;
            left += usize::try_from(n).unwrap_or(0);
        }
        Ok(left)
    })
}

/// A payment made under the keys of a purpose and a seed, as far as it got.
enum Keyed {
    /// None made: the key to pay under.
    Unpaid([u8; 32]),
    /// Made, its outcome not known: its id.
    Under(String),
    Paid(Payment),
}

/// The most payments, each given up, a purpose and a seed make before it
/// is refused for good.
const ATTEMPTS: u32 = 8;

fn attempt_key(tag: &str, seed: &[u8; 32], attempt: u32) -> [u8; 32] {
    match attempt {
        0 => tagged_hash(tag, &[seed]),
        n => tagged_hash(tag, &[seed, &n.to_be_bytes()]),
    }
}

/// Where the payment of `payer` under `tag` and `seed` stands. The first
/// is paid under the key of the seed alone; each one given up by its hub
/// leaves the next its own key, so that at most one is ever paid.
fn keyed<U: Transport>(payer: &Wallet<U>, tag: &str, seed: &[u8; 32]) -> Result<Keyed, Error> {
    for attempt in 0..ATTEMPTS {
        let key = attempt_key(tag, seed, attempt);
        let Some(sent) = payer.sent_by_key(&key)? else {
            return Ok(Keyed::Unpaid(key));
        };
        match sent.state {
            State::Abandoned(_) => {}
            State::Done => return Ok(Keyed::Paid(payer.payment(&sent.id)?)),
            _ => return Ok(Keyed::Under(sent.id)),
        }
    }
    Err(Error::Invalid(
        "a bearer note's payment refused again and again".into(),
    ))
}

/// The payment of `payer` under `tag` and `seed`, made by `pay` under the
/// key it is given if none was: a hub refusing it for fees changed is
/// asked its fees and paid them, once; one under way is finished first.
async fn pay_keyed<U: Transport, F: Future<Output = Result<crate::Paid, Error>>>(
    payer: &Wallet<U>,
    url: &str,
    tag: &str,
    seed: &[u8; 32],
    pay: impl Fn([u8; 32]) -> F,
) -> Result<Payment, Error> {
    let (mut refreshed, mut resumed) = (false, false);
    loop {
        match keyed(payer, tag, seed)? {
            Keyed::Paid(payment) => return Ok(payment),
            Keyed::Under(_) if !resumed => {
                resumed = true;
                in_lane(Lane::Fresh, payer.resume()).await?;
            }
            Keyed::Under(id) => {
                let reason = "under way".into();
                return Err(Error::Pending { id, reason });
            }
            Keyed::Unpaid(key) => match pay(key).await {
                Ok(paid) => return Ok(paid.payment),
                Err(Error::Refused { problem, .. }) if problem.code == Code::Fee && !refreshed => {
                    tracing::info!(%url, %problem, "fees changed, paying the new ones");
                    refreshed = true;
                    payer.refresh(url).await?;
                }
                Err(e) => return Err(e),
            },
        }
    }
}

fn component_version(c: &Connection) -> Result<Option<i64>, Error> {
    licash_store::component_version(c, COMPONENT).map_err(stored)
}

/// Make the bearer notes' table in `tx`, if none: whether this build
/// writes it.
fn writable(tx: &Transaction) -> Result<bool, Error> {
    match component_version(tx)? {
        Some(VERSION) => Ok(true),
        Some(_) => Ok(false),
        None => {
            licash_store::component_in(tx, COMPONENT, VERSION, SCHEMA).map_err(stored)?;
            Ok(true)
        }
    }
}
