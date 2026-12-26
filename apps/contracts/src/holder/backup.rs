//! A funded contract as a backup record, and a record imported into a
//! wallet restored from its seed.
//!
//! A contract's record has a body written once and a status that changes.
//! The body is the holder's compact snapshot ([`Holder::to_compact_bytes`]:
//! the signed graph and the hub's signatures, which her seed cannot
//! rebuild) with the contract's row as it was opened. The status is the
//! little that changes after, and matters to safety: what she funded and
//! whether her wallet received it, her fold's txid, her fee ceilings (which
//! change only as she approves a hub's fees), and whether her recovery is
//! past giving up.
//!
//! That recovery is a record of its own, its body the recovery as
//! `recovery::exported` keeps it: tens of KB of her claim's filing, so
//! that a restored wallet that recovers again files the same claim. A
//! recovery still revocable is not kept: it is given up, or goes on, with
//! the wallet that has it.
//!
//! A contract that is over (given up, its F dead, past its close, its
//! recovery done or lost) is no record: its objects then expire.
//!
//! A statement's input (`statement.input` beside a contract's instances) is
//! not a record's: this build writes none, and a contract's proofs are made
//! again from its snapshot.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

use anyhow::{bail, ensure, Context as _, Result};
use bitcoin::consensus::{deserialize, serialize};
use bitcoin::hashes::{sha256, Hash as _};
use bitcoin::{OutPoint, Txid};
use licash_api::Fees;
use licash_contract::opening::{Context, Fate, Holder, Phase, Trust};
use licash_wallet::{BackupRecord, RestoredRecord, Transport, Wallet};

use super::recovery::{self, Stage};
use super::store::{Contract, New, RecoveryRow, Restoring, Store};

/// The most a contract record's status holds, in bytes.
pub const STATUS_MAX: usize = 4096;

/// The first byte of a body: which record it is, and its version.
const CONTRACT_BODY: u8 = 1;
const RECOVERY_BODY: u8 = 2;
const STATUS_VERSION: u8 = 1;
const KEY_TAG: &[u8] = b"licash/contract-backup/v1";
const RECOVERY_KEY_TAG: &[u8] = b"licash/contract-backup/recovery/v1";

/// A record, as the wallet keeps it: `key` names it without naming the
/// contract, `body` is written once, `status` often (none of a recovery's),
/// and `urgent` is whether what it holds is not backed up elsewhere and
/// cannot be rebuilt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractRecord {
    pub key: [u8; 32],
    pub body: Vec<u8>,
    pub status: Vec<u8>,
    pub urgent: bool,
}

/// What importing a record came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Import {
    /// A contract kept: its fate open, to be found again from the chain.
    Imported([u8; 32]),
    /// The wallet holds a contract of that id: left as it is.
    AlreadyHeld([u8; 32]),
    /// A contract's recovery kept.
    RecoveryImported([u8; 32]),
    /// The contract has a recovery: left as it is.
    RecoveryAlreadyHeld([u8; 32]),
    Refused {
        key: [u8; 32],
        reason: String,
    },
}

/// The key of the record of contract `id`.
pub fn key_of(id: &[u8; 32]) -> [u8; 32] {
    tagged(KEY_TAG, id)
}

/// The key of the record of the recovery of contract `id`.
pub fn recovery_key_of(id: &[u8; 32]) -> [u8; 32] {
    tagged(RECOVERY_KEY_TAG, id)
}

fn tagged(tag: &[u8], id: &[u8; 32]) -> [u8; 32] {
    let mut bytes = tag.to_vec();
    bytes.extend_from_slice(id);
    sha256::Hash::hash(&bytes).to_byte_array()
}

/// A record of each contract of `wallet` that is funded and not over at
/// `tip`, in the order of its list, each followed by that of its recovery
/// if it is past giving up. One whose snapshot cannot be read is left out,
/// as `resume` leaves it; a recovery this build cannot read is too, its
/// contract's status telling there is one.
pub fn backup_records<T: Transport>(wallet: &Wallet<T>, tip: u32) -> Result<Vec<ContractRecord>> {
    records_under(wallet, tip, &crate::trust(wallet.network())?)
}

/// [`backup_records`] of a process under `trust`. On regtest one of the
/// other mode ([`super::other_mode`]), which that process does not carry
/// on, is made under its own mode's trust all the same: a set published
/// replaces the last, so a process of either mode keeps both modes'.
fn records_under<T: Transport>(
    wallet: &Wallet<T>,
    tip: u32,
    trust: &Trust,
) -> Result<Vec<ContractRecord>> {
    let Some(store) = Store::existing(wallet.path())? else {
        return Ok(Vec::new());
    };
    let seed = wallet.contract_secrets().seed;
    let profile = wallet.network();
    let ceilings = store.ceilings()?;
    let mut records = Vec::new();
    for c in store.list()? {
        let recovery = (store.recovery(&c.id)?).filter(|r| r.irrevocable);
        let ended = [Stage::Done, Stage::Lost].map(Stage::as_str);
        let over = c.abandoned.is_some()
            || c.fate == Some(Fate::Dead)
            || tip >= c.close_height
            || recovery
                .as_ref()
                .is_some_and(|r| ended.contains(&r.stage.as_str()));
        if c.phase < Phase::Funded || over {
            continue;
        }
        let ctx = Context {
            tip: 0,
            trust: match super::other_mode(profile, c.mock, trust) {
                true => crate::trust_in(profile, !c.mock)?,
                false => *trust,
            },
        };
        let body = match body_of(wallet.path().to_path_buf(), &store, &c, &seed, &ctx) {
            Ok(body) => body,
            Err(e) => {
                tracing::warn!(id = %crate::hex_id(&c.id), "a contract's backup record not made: {e:#}");
                continue;
            }
        };
        let status = Status {
            funded: store.funded_of(&c.id)?,
            fold: c.folded,
            fees: ceilings.get(&c.id).copied().unwrap_or_default(),
            recovery: recovery.is_some(),
        };
        let urgent = status.urgent();
        records.push(ContractRecord {
            key: key_of(&c.id),
            body,
            status: status.encode()?,
            urgent,
        });
        if let Some(row) = recovery {
            match recovery::exported(&row) {
                Ok(row) => records.push(ContractRecord {
                    key: recovery_key_of(&c.id),
                    body: RecoveryBody { row }.encode(),
                    status: Vec::new(),
                    urgent: true,
                }),
                Err(e) => {
                    tracing::warn!(id = %crate::hex_id(&c.id), "a recovery's backup record not made: {e:#}");
                }
            }
        }
    }
    Ok(records)
}

/// Hand `wallet` the records of its contracts as of `tip` to back up, as the
/// whole current set: how many. None where it has no contract, and its
/// contracts store is not made for it; a restore's records, not yet held
/// again, are then carried by the backups until their objects expire.
pub fn publish<T: Transport>(wallet: &Wallet<T>, tip: u32) -> Result<usize> {
    publish_under(wallet, tip, &crate::trust(wallet.network())?)
}

/// [`publish`] of a process under `trust`.
fn publish_under<T: Transport>(wallet: &Wallet<T>, tip: u32, trust: &Trust) -> Result<usize> {
    if super::list(wallet.path())?.is_empty() {
        return Ok(0);
    }
    let records: Vec<BackupRecord> = records_under(wallet, tip, trust)?
        .into_iter()
        .map(|r| BackupRecord {
            key: r.key,
            body: r.body,
            status: r.status,
            urgent: r.urgent,
        })
        .collect();
    let set = records.len();
    wallet.set_backup_records(records)?;
    Ok(set)
}

/// What importing a restore's contract records came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Brought {
    /// Contracts kept, held until their owner confirms.
    pub contracts: u32,
    /// Recoveries kept.
    pub recoveries: u32,
    /// A record refused, with its reason, or whose body no hub holds: told,
    /// not failed, for the restore ran and runs again.
    pub problems: Vec<String>,
}

/// Import the contract records a restore of `wallet` found. Its contracts
/// store is made only if a record has a body.
pub fn import_restored<T: Transport>(wallet: &Wallet<T>, found: &[RestoredRecord]) -> Brought {
    let mut brought = Brought::default();
    let mut records = Vec::new();
    for r in found {
        match &r.body {
            Some(body) => records.push(ContractRecord {
                key: r.key,
                body: body.clone(),
                status: r.status.clone(),
                urgent: false,
            }),
            None => brought.problems.push(format!(
                "contract record {}: no hub holds its body",
                short(&r.key)
            )),
        }
    }
    if records.is_empty() {
        return brought;
    }
    match import_records(wallet, &records) {
        Ok(imports) => brought.tally(&imports),
        Err(e) => brought
            .problems
            .push(format!("contract records not imported: {e:#}")),
    }
    brought
}

impl Brought {
    fn tally(&mut self, imports: &[Import]) {
        for import in imports {
            match import {
                Import::Imported(_) => self.contracts += 1,
                Import::RecoveryImported(_) => self.recoveries += 1,
                Import::AlreadyHeld(_) | Import::RecoveryAlreadyHeld(_) => {}
                Import::Refused { key, reason } => {
                    self.problems
                        .push(format!("contract record {}: {reason}", short(key)));
                }
            }
        }
    }
}

fn short(key: &[u8; 32]) -> String {
    hex::encode(&key[..4])
}

type Made = HashMap<(PathBuf, [u8; 32]), Vec<u8>>;

/// The bodies made in this process, by wallet file and contract.
static MADE: std::sync::LazyLock<Mutex<Made>> = std::sync::LazyLock::new(Default::default);

/// Contract `c`'s body, made once for this process: it does not change.
fn body_of(
    file: PathBuf,
    store: &Store,
    c: &Contract,
    seed: &[u8; 32],
    ctx: &Context,
) -> Result<Vec<u8>> {
    let key = (file, c.id);
    if let Some(body) = MADE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return Ok(body.clone());
    }
    let (state, _) = store.state(&c.id)?;
    let holder = Holder::load(&state, seed, ctx)?;
    ensure!(
        holder.phase() >= Phase::Funded,
        "not funded in its snapshot"
    );
    let body = Body {
        hub: c.hub.clone(),
        mock: c.mock,
        deposit: c.deposit,
        value: c.value,
        price: c.price,
        cap: c.cap,
        assert_height: c.assert_height,
        close_height: c.close_height,
        since: c.since,
        created_at: c.created_at,
        compact: holder.to_compact_bytes(),
    }
    .encode();
    MADE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, body.clone());
    Ok(body)
}

/// Keep each of `records` of `wallet`, contracts first whatever the order
/// they come in, the results in the order they came. A contract is kept only
/// if the wallet holds none of that id (one held is never overwritten), was
/// restored from the seed its contract was opened under, and the record is
/// funded and consistent with its signed terms. It is held as a restored
/// copy is ([`recovery::guard_restored`]); her consent to exit is not
/// imported. A recovery is kept only for a contract the wallet holds,
/// imported now or before, which has none, and lifts that hold: its request
/// is pinned. A contract whose recovery is missing or refused stays held.
/// Importing again changes nothing.
pub fn import_records<T: Transport>(
    wallet: &Wallet<T>,
    records: &[ContractRecord],
) -> Result<Vec<Import>> {
    import_under(wallet, records, &crate::trust(wallet.network())?)
}

/// [`import_records`] in a process under `trust`. On regtest a contract of
/// the other mode ([`super::other_mode`]) is refused, naming the mode a
/// restore keeps it in.
fn import_under<T: Transport>(
    wallet: &Wallet<T>,
    records: &[ContractRecord],
    trust: &Trust,
) -> Result<Vec<Import>> {
    let store = Store::open(wallet.path())?;
    let seed = wallet.contract_secrets().seed;
    let ctx = Context {
        tip: 0,
        trust: *trust,
    };
    let is_recovery = |r: &ContractRecord| r.body.first() == Some(&RECOVERY_BODY);
    let mut order: Vec<usize> = (0..records.len()).collect();
    order.sort_by_key(|&i| is_recovery(&records[i]));
    let mut done: Vec<Option<Import>> = vec![None; records.len()];
    for i in order {
        let record = &records[i];
        let kept = match is_recovery(record) {
            true => import_recovery(&store, record),
            false => import_contract(&store, record, &seed, wallet.network(), &ctx),
        };
        done[i] = Some(kept.unwrap_or_else(|e| Import::Refused {
            key: record.key,
            reason: format!("{e:#}"),
        }));
    }
    Ok(done.into_iter().flatten().collect())
}

fn import_recovery(store: &Store, record: &ContractRecord) -> Result<Import> {
    let RecoveryBody { row } = RecoveryBody::decode(&record.body).context("its body")?;
    ensure!(
        recovery_key_of(&row.id) == record.key,
        "its key is not its contract's recovery's"
    );
    ensure!(record.status.is_empty(), "a recovery record has no status");
    recovery::check_row(&row)?;
    Ok(match store.restore_recovery(&row)? {
        true => Import::RecoveryImported(row.id),
        false => Import::RecoveryAlreadyHeld(row.id),
    })
}

fn import_contract(
    store: &Store,
    record: &ContractRecord,
    seed: &[u8; 32],
    profile: licash::spend::ChainProfile,
    ctx: &Context,
) -> Result<Import> {
    let body = Body::decode(&record.body).context("its body")?;
    let status = Status::decode(&record.status).context("its status")?;
    ensure!(
        !super::other_mode(profile, body.mock, &ctx.trust),
        "its contract is of the other mode on regtest: a wallet restored under {} keeps it",
        super::mode_of(body.mock)
    );
    let graph = Holder::graph_of(&body.compact).context("its snapshot")?;
    super::on_a_trusted_curve(&body.hub, graph, profile, &ctx.trust, false)?;
    let holder = Holder::load_compact(&body.compact, seed, ctx).context("its snapshot")?;
    let id = holder.id();
    ensure!(key_of(&id) == record.key, "its key is not its contract's");
    ensure!(
        holder.phase() >= Phase::Funded,
        "its contract is short of Funded: nothing of it is signed"
    );
    ensure!(
        body.mock == ctx.trust.mock,
        "its contract is of another authority than this wallet's"
    );
    let signed = holder.signed()?;
    let parts = signed.base.parts();
    let deposit = signed.base.deposit_outpoint();
    ensure!(
        body.deposit.txid.to_byte_array() == deposit.txid
            && body.deposit.vout == deposit.index
            && body.cap == parts.cap
            && body.assert_height == parts.graph.request_height
            && body.close_height == parts.graph.close_height,
        "its row disagrees with its signed terms"
    );
    let state = holder.to_bytes();
    let new = New {
        id,
        hub: &body.hub,
        mock: body.mock,
        deposit: body.deposit,
        value: body.value,
        price: body.price,
        cap: body.cap,
        assert_height: body.assert_height,
        close_height: body.close_height,
        since: body.since,
        state: &state,
    };
    let kept = store.restore(&Restoring {
        new: &new,
        fees: &status.fees,
        funding: signed.funding.compute_txid(),
        created_at: body.created_at,
        funded: status.funded,
        fold: status.fold,
    })?;
    Ok(match kept {
        true => Import::Imported(id),
        false => Import::AlreadyHeld(id),
    })
}

/// What a contract record's body holds: her row as the contract opened.
struct Body {
    hub: String,
    mock: bool,
    deposit: OutPoint,
    value: u64,
    price: u64,
    cap: u32,
    assert_height: u32,
    close_height: u32,
    since: u32,
    created_at: i64,
    compact: Vec<u8>,
}

impl Body {
    fn encode(&self) -> Vec<u8> {
        let mut w = Writer(vec![CONTRACT_BODY]);
        w.blob(self.hub.as_bytes());
        w.0.push(u8::from(self.mock));
        w.0.extend(serialize(&self.deposit));
        w.0.extend(self.value.to_be_bytes());
        w.0.extend(self.price.to_be_bytes());
        for n in [self.cap, self.assert_height, self.close_height, self.since] {
            w.0.extend(n.to_be_bytes());
        }
        w.0.extend(self.created_at.to_be_bytes());
        w.blob(&self.compact);
        w.0
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        ensure!(
            r.u8()? == CONTRACT_BODY,
            "a body of a kind or version this build does not read"
        );
        let hub = String::from_utf8(r.blob()?.to_vec())?;
        let mock = r.flag()?;
        let deposit = deserialize(r.take(36)?)?;
        let body = Self {
            hub,
            mock,
            deposit,
            value: r.u64()?,
            price: r.u64()?,
            cap: r.u32()?,
            assert_height: r.u32()?,
            close_height: r.u32()?,
            since: r.u32()?,
            created_at: r.i64()?,
            compact: r.blob()?.to_vec(),
        };
        r.end()?;
        Ok(body)
    }
}

/// A recovery record's body: its row, as `recovery::exported` keeps it.
struct RecoveryBody {
    row: RecoveryRow,
}

impl RecoveryBody {
    fn encode(&self) -> Vec<u8> {
        let row = &self.row;
        let mut w = Writer(vec![RECOVERY_BODY]);
        w.0.extend(row.id);
        w.0.extend(row.format.to_be_bytes());
        w.blob(row.stage.as_bytes());
        w.0.extend(row.created_at.to_be_bytes());
        w.blob(&row.state);
        w.0
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        ensure!(
            r.u8()? == RECOVERY_BODY,
            "a body of a kind or version this build does not read"
        );
        let row = RecoveryRow {
            id: r.take(32)?.try_into()?,
            format: r.i64()?,
            stage: String::from_utf8(r.blob()?.to_vec())?,
            irrevocable: true,
            created_at: r.i64()?,
            state: r.blob()?.to_vec(),
            error: None,
        };
        r.end()?;
        Ok(Self { row })
    }
}

/// What a contract record's status holds: what changes after the contract
/// is funded.
struct Status {
    /// What she funded and when her wallet received its notes.
    funded: Option<(u64, Option<i64>)>,
    fold: Option<Txid>,
    fees: Fees,
    /// Her recovery is past giving up: a record of its own keeps it.
    recovery: bool,
}

impl Status {
    /// Irrevocable (a fold signed, her recovery past giving up), or funded
    /// notes not yet received: what no later copy of the wallet can know.
    fn urgent(&self) -> bool {
        self.fold.is_some()
            || self.recovery
            || self.funded.is_some_and(|(_, received)| received.is_none())
    }

    /// Its bytes, refused should they pass [`STATUS_MAX`].
    fn encode(&self) -> Result<Vec<u8>> {
        let mut w = Writer(vec![STATUS_VERSION]);
        match self.funded {
            Some((amount, received)) => {
                w.0.push(1);
                w.0.extend(amount.to_be_bytes());
                match received {
                    Some(at) => {
                        w.0.push(1);
                        w.0.extend(at.to_be_bytes());
                    }
                    None => w.0.push(0),
                }
            }
            None => w.0.push(0),
        }
        match &self.fold {
            Some(txid) => {
                w.0.push(1);
                w.0.extend(serialize(txid));
            }
            None => w.0.push(0),
        }
        w.blob(&serde_json::to_vec(&self.fees).expect("fees"));
        w.0.push(u8::from(self.recovery));
        ensure!(
            w.0.len() <= STATUS_MAX,
            "a status of {} bytes, more than {STATUS_MAX}",
            w.0.len()
        );
        Ok(w.0)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= STATUS_MAX,
            "a status of {} bytes, more than {STATUS_MAX}",
            bytes.len()
        );
        let mut r = Reader(bytes);
        ensure!(
            r.u8()? == STATUS_VERSION,
            "a status of a version this build does not read"
        );
        let funded = match r.flag()? {
            true => {
                let amount = r.u64()?;
                let received = r.flag()?.then(|| r.i64()).transpose()?;
                Some((amount, received))
            }
            false => None,
        };
        let fold = match r.flag()? {
            true => Some(deserialize(r.take(32)?)?),
            false => None,
        };
        let fees = serde_json::from_slice(r.blob()?)?;
        let recovery = r.flag()?;
        r.end()?;
        Ok(Self {
            funded,
            fold,
            fees,
            recovery,
        })
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn blob(&mut self, bytes: &[u8]) {
        self.0.extend((bytes.len() as u32).to_be_bytes());
        self.0.extend(bytes);
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(self.0.len() >= n, "cut short");
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn flag(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => bail!("a flag of {other}"),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into()?))
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(self.take(8)?.try_into()?))
    }
    fn blob(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn end(&self) -> Result<()> {
        ensure!(self.0.is_empty(), "trailing bytes");
        Ok(())
    }
}

#[cfg(test)]
mod vectors;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{opened_slim, Offline, Opened};
    use licash::spend::ChainProfile;
    use licash_contract::opening::Trust;

    const TIP: u32 = 100;

    struct Home {
        _dir: tempfile::TempDir,
        wallet: Wallet<Offline>,
        store: Store,
    }

    impl Home {
        fn new(seed: u8) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let wallet = Wallet::create(
                &dir.path().join("wallet.sqlite"),
                &[seed; 32],
                ChainProfile::Core30DefaultRegtest,
                Offline,
            )
            .unwrap();
            let store = Store::open(wallet.path()).unwrap();
            Self {
                _dir: dir,
                wallet,
                store,
            }
        }

        /// A wallet of the test seed holding the contract of `saved`, funded
        /// and live, with `funded` sat of it hers.
        fn funded(saved: &Opened, funded: u64) -> (Self, [u8; 32]) {
            let home = Self::new(7);
            let id = home.keep(saved, funded);
            (home, id)
        }

        fn keep(&self, saved: &Opened, funded: u64) -> [u8; 32] {
            crate::holder::keep_funded(&self.store, saved, "http://hub.example", funded).unwrap()
        }

        fn records(&self) -> Vec<ContractRecord> {
            backup_records(&self.wallet, TIP).unwrap()
        }

        fn import(&self, records: &[ContractRecord]) -> Vec<Import> {
            import_records(&self.wallet, records).unwrap()
        }

        fn contract(&self, id: &[u8; 32]) -> Option<Contract> {
            self.store.list().unwrap().into_iter().find(|c| &c.id == id)
        }

        /// The keys of the records its wallet holds to back up.
        fn held(&self) -> std::collections::BTreeSet<[u8; 32]> {
            let c = rusqlite::Connection::open(self.wallet.path()).unwrap();
            let mut stmt = c.prepare("SELECT key FROM records").unwrap();
            let keys = stmt.query_map([], |r| r.get(0)).unwrap();
            keys.map(Result::unwrap).collect()
        }

        /// Its bodies made again, as a process started anew makes them.
        fn restarted(&self) {
            let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
            made.retain(|(file, _), _| file != self.wallet.path());
        }
    }

    const REGTEST: ChainProfile = ChainProfile::Core30DefaultRegtest;

    /// `home`'s contract `id`, past giving up its recovery, published by a
    /// process of its mode under `own`, then by one of the other mode under
    /// `other` after a restart, and again by one of its own: its record and
    /// its recovery's held each time, and alike.
    fn kept_across_modes(home: &Home, id: &[u8; 32], own: &Trust, other: &Trust) {
        recover(home, id, "claimed", 2_000);
        let both = std::collections::BTreeSet::from([key_of(id), recovery_key_of(id)]);
        assert_eq!(publish_under(&home.wallet, TIP, own).unwrap(), 2);
        assert_eq!(home.held(), both);
        let records = records_under(&home.wallet, TIP, own).unwrap();
        for trust in [other, own] {
            home.restarted();
            assert_eq!(publish_under(&home.wallet, TIP, trust).unwrap(), 2);
            assert_eq!(home.held(), both);
            assert_eq!(records_under(&home.wallet, TIP, trust).unwrap(), records);
        }
    }

    #[test]
    fn a_mock_contract_keeps_its_records_published_in_the_experiment() {
        let mock = crate::trust_in(REGTEST, false).unwrap();
        let experiment = crate::trust_in(REGTEST, true).unwrap();
        let (home, id) = Home::funded(opened_slim(), 0);
        kept_across_modes(&home, &id, &mock, &experiment);
    }

    #[test]
    fn a_contract_of_the_experiment_keeps_its_records_published_out_of_it() {
        let mock = crate::trust_in(REGTEST, false).unwrap();
        let experiment = crate::trust_in(REGTEST, true).unwrap();
        let home = Home::new(7);
        let saved = crate::testing::opened_experimental();
        let id = crate::holder::keep_funded_under(
            &home.store,
            saved,
            "http://hub.example",
            0,
            &experiment,
        )
        .unwrap();
        kept_across_modes(&home, &id, &experiment, &mock);
    }

    /// A restore refuses a contract of the other mode on regtest, naming
    /// the mode it is kept in, and its recovery with it: imported by a
    /// wallet of that mode.
    #[test]
    fn a_record_of_the_other_mode_on_regtest_is_refused_naming_its_mode() {
        let mock = crate::trust_in(REGTEST, false).unwrap();
        let experiment = crate::trust_in(REGTEST, true).unwrap();
        let (of_mock, mock_id) = Home::funded(opened_slim(), 0);
        recover(&of_mock, &mock_id, "claimed", 2_000);
        let of_experiment = Home::new(7);
        let saved = crate::testing::opened_experimental();
        let hub = "http://hub.example";
        let experiment_id =
            crate::holder::keep_funded_under(&of_experiment.store, saved, hub, 0, &experiment)
                .unwrap();
        recover(&of_experiment, &experiment_id, "claimed", 2_000);
        for (home, id, own, other, needs) in [
            (
                &of_mock,
                mock_id,
                &mock,
                &experiment,
                "mock proofs, without",
            ),
            (
                &of_experiment,
                experiment_id,
                &experiment,
                &mock,
                "the experiment on",
            ),
        ] {
            let records = records_under(&home.wallet, TIP, own).unwrap();
            let there = Home::new(7);
            let done = import_under(&there.wallet, &records, other).unwrap();
            assert!(
                matches!(&done[..], [Import::Refused { reason, .. }, Import::Refused { reason: no, .. }]
                    if reason.contains("other mode") && reason.contains(needs) && no.contains("no contract")),
                "{done:?}"
            );
            assert!(there.store.list().unwrap().is_empty());
            assert_eq!(
                import_under(&there.wallet, &records, own).unwrap(),
                vec![Import::Imported(id), Import::RecoveryImported(id)]
            );
        }
    }

    #[test]
    fn a_contract_on_bls12_381_is_imported_under_the_mock_alone() {
        let graph = licash_contract::BLS12_381_GRAPH;
        let saved = crate::testing::build_for(graph, crate::testing::opened().seed);
        let (home, id) = Home::funded(&saved, 0);
        let records = home.records();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wallet.sqlite");
        let signet = ChainProfile::Core30Signet;
        let elsewhere = Wallet::create(&path, &[7; 32], signet, Offline).unwrap();
        let refused = import_records(&elsewhere, &records).unwrap();
        assert!(
            matches!(&refused[..], [Import::Refused { reason, .. }] if reason.contains("BLS12-381")),
            "{refused:?}"
        );
        assert!(Store::open(&path).unwrap().list().unwrap().is_empty());
        assert_eq!(Home::new(7).import(&records), [Import::Imported(id)]);
    }

    #[test]
    fn a_funded_contract_not_over_is_one_record_of_a_large_body_and_a_small_status() {
        let (home, id) = Home::funded(opened_slim(), 5_000);
        let records = home.records();
        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r.key, key_of(&id));
        assert_ne!(r.key, id);
        assert!(r.urgent, "funded notes not received yet");
        eprintln!("body {} status {}", r.body.len(), r.status.len());
        assert!(r.status.len() < 512 && r.body.len() < 400_000);
        assert!(r.body.len() < opened_slim().holder.len());
        home.store.funded_received(&id).unwrap();
        assert!(!home.records()[0].urgent);
    }

    #[test]
    fn a_contract_short_of_funded_or_over_is_no_record() {
        let (home, id) = Home::funded(opened_slim(), 0);
        let at = |tip| backup_records(&home.wallet, tip).unwrap().len();
        assert_eq!((at(503), at(504)), (1, 0));
        home.store.set_fate(&id, Fate::Dead).unwrap();
        assert_eq!(at(TIP), 0);
        home.store.set_fate(&id, Fate::Open).unwrap();
        assert_eq!(at(TIP), 1);
        home.store
            .save(&id, Phase::Signing, None, &opened_slim().holder)
            .unwrap();
        assert_eq!(at(TIP), 0);
        home.store
            .save(&id, Phase::Funded, None, &opened_slim().holder)
            .unwrap();
        home.store.start_recovery(&id, 2, "claimed", b"{}").unwrap();
        assert!(home
            .store
            .save_recovery(&id, ("claimed", b"{}"), "done", true, b"{}")
            .unwrap());
        assert_eq!(at(TIP), 0, "a recovery done");
        let (lost, id) = Home::funded(opened_slim(), 0);
        lost.store.start_recovery(&id, 2, "claimed", b"{}").unwrap();
        assert!(lost
            .store
            .save_recovery(&id, ("claimed", b"{}"), "lost", true, b"{}")
            .unwrap());
        assert!(lost.records().is_empty(), "a recovery lost");
    }

    /// A recovery past giving up of `home`'s contract `id`, whose state
    /// holds `notes` bytes of hex, at stage `claimed` (or `stage`).
    fn recover(home: &Home, id: &[u8; 32], stage: &str, notes: usize) {
        home.store.start_recovery(id, 2, "claimed", b"{}").unwrap();
        let state = format!("{{\"notes\":[\"{}\"]}}", "ab".repeat(notes / 2));
        assert!(home
            .store
            .save_recovery(id, ("claimed", b"{}"), stage, true, state.as_bytes())
            .unwrap());
    }

    fn rows(records: &[ContractRecord]) -> (Vec<&ContractRecord>, Vec<&ContractRecord>) {
        records
            .iter()
            .partition(|r| r.body.first() == Some(&CONTRACT_BODY))
    }

    #[test]
    fn a_revocable_recovery_is_not_a_record_and_a_signed_one_is_a_record_of_its_own() {
        let (home, id) = Home::funded(opened_slim(), 0);
        home.store.start_recovery(&id, 2, "claimed", b"{}").unwrap();
        let revocable = home.records();
        assert_eq!(revocable.len(), 1);
        assert!(!revocable[0].urgent);
        recover(&home, &id, "claimed", 60_000);
        let records = home.records();
        let (contract, recovery) = rows(&records);
        assert_eq!((contract.len(), recovery.len()), (1, 1));
        assert_eq!(records[0].key, key_of(&id));
        assert_eq!(records[1].key, recovery_key_of(&id));
        assert_ne!(records[1].key, records[0].key);
        assert!(contract[0].urgent && recovery[0].urgent);
        assert_eq!(contract[0].body, revocable[0].body);
        assert!(
            contract[0].status.len() < 512,
            "{}",
            contract[0].status.len()
        );
        assert!(recovery[0].status.is_empty());
        eprintln!("recovery body {}", recovery[0].body.len());
        assert!(recovery[0].body.len() > 60_000);
    }

    #[test]
    fn a_large_recovery_round_trips_through_its_own_record_in_any_order() {
        let (home, id) = Home::funded(opened_slim(), 0);
        recover(&home, &id, "claimed", 60_000);
        let records = home.records();
        let reversed: Vec<_> = records.iter().rev().cloned().collect();

        let there = Home::new(7);
        assert_eq!(
            there.import(&reversed),
            vec![Import::RecoveryImported(id), Import::Imported(id)]
        );
        let (was, now) = (
            home.store.recovery(&id).unwrap().unwrap(),
            there.store.recovery(&id).unwrap().unwrap(),
        );
        assert_eq!(
            (&now.stage, now.format, now.irrevocable, now.created_at),
            (&was.stage, was.format, true, was.created_at)
        );
        assert!(now.state == recovery::exported(&was).unwrap().state);
        assert!(there.contract(&id).unwrap().forced);
        assert_eq!(there.store.request_guard(&id).unwrap(), None);
        assert_eq!(there.records(), records);
        assert_eq!(
            there.import(&records),
            vec![Import::AlreadyHeld(id), Import::RecoveryAlreadyHeld(id)]
        );
    }

    #[test]
    fn a_contract_whose_recovery_record_is_missing_or_refused_stays_held() {
        let (home, id) = Home::funded(opened_slim(), 0);
        recover(&home, &id, "claimed", 2_000);
        let records = home.records();
        let held = Some(super::super::store::RequestGuard::Restored);

        let missing = Home::new(7);
        assert_eq!(missing.import(&records[..1]), vec![Import::Imported(id)]);
        assert!(missing.store.recovery(&id).unwrap().is_none());
        assert_eq!(missing.store.request_guard(&id).unwrap(), held);

        let mut forged = records[1].clone();
        forged.key = [3; 32];
        let mut cut = records[1].clone();
        cut.body.truncate(50);
        for bad in [forged, cut] {
            let refused = Home::new(7);
            let done = refused.import(&[records[0].clone(), bad]);
            assert_eq!(done[0], Import::Imported(id));
            assert!(matches!(done[1], Import::Refused { .. }), "{done:?}");
            assert!(refused.store.recovery(&id).unwrap().is_none());
            assert_eq!(refused.store.request_guard(&id).unwrap(), held);
        }

        let none = Home::new(7);
        let done = none.import(&records[1..]);
        assert!(
            matches!(&done[0], Import::Refused { reason, .. } if reason.contains("no contract"))
        );
        assert!(none.store.list().unwrap().is_empty());
        assert!(none.store.recovery(&id).unwrap().is_none());
    }

    #[test]
    fn a_recovery_record_never_replaces_a_recovery_kept_and_keeps_a_seen_request() {
        let (home, id) = Home::funded(opened_slim(), 0);
        recover(&home, &id, "claimed", 2_000);
        let records = home.records();
        let there = Home::new(7);
        there.keep(opened_slim(), 0);
        there
            .store
            .start_recovery(&id, 2, "claimed", b"{}")
            .unwrap();
        let kept = there.store.recovery(&id).unwrap().unwrap();
        assert_eq!(
            there.import(&records[1..]),
            vec![Import::RecoveryAlreadyHeld(id)]
        );
        assert_eq!(there.store.recovery(&id).unwrap().unwrap(), kept);

        let seen = Home::new(7);
        seen.import(&records[..1]);
        seen.store.saw_request(&id, 7, &[8; 32]).unwrap();
        assert_eq!(
            seen.import(&records[1..]),
            vec![Import::RecoveryImported(id)]
        );
        assert_eq!(
            seen.store.request_guard(&id).unwrap(),
            Some(super::super::store::RequestGuard::Seen(7, [8; 32]))
        );
    }

    #[test]
    fn a_recovery_that_only_watches_leaves_its_records_as_they_were_and_a_step_changes_them() {
        let (home, id) = Home::funded(opened_slim(), 0);
        home.store.start_recovery(&id, 2, "claimed", b"{}").unwrap();
        let save = |from: &str, stage: &str, state: &str| {
            assert!(home
                .store
                .save_recovery(
                    &id,
                    (from, &home.store.recovery(&id).unwrap().unwrap().state),
                    stage,
                    true,
                    state.as_bytes()
                )
                .unwrap());
        };
        save(
            "claimed",
            "requested",
            r#"{"amount":4,"r_height":10,"from":10,"next_at":50}"#,
        );
        let first = home.records();
        for from in [11, 12, 400] {
            let was = home.store.recovery(&id).unwrap().unwrap();
            save(
                "requested",
                "requested",
                &format!(r#"{{"amount":4,"r_height":10,"from":{from},"next_at":50}}"#),
            );
            assert_ne!(home.store.recovery(&id).unwrap().unwrap().state, was.state);
            assert_eq!(home.records(), first);
        }
        save(
            "requested",
            "asserted",
            r#"{"amount":4,"r_height":10,"from":20,"next_at":21}"#,
        );
        let asserted = home.records();
        assert_ne!(asserted, first);
        save(
            "asserted",
            "asserted",
            r#"{"amount":4,"r_height":10,"from":30,"next_at":31}"#,
        );
        assert_eq!(home.records(), asserted, "the next block, each step");
        save(
            "asserted",
            "asserted",
            r#"{"amount":4,"r_height":10,"from":30,"next_at":31,"verified":true}"#,
        );
        assert_ne!(home.records(), asserted);
        save(
            "asserted",
            "requested",
            r#"{"amount":4,"r_height":10,"from":30,"next_at":60}"#,
        );
        assert_ne!(home.records(), first, "another deadline is another step");
        assert_eq!(home.records()[0], first[0]);
    }

    #[test]
    fn the_fee_ceilings_in_a_status_change_only_as_she_approves_a_hub_s_fees() {
        let (home, id) = Home::funded(opened_slim(), 0);
        let before = home.records();
        super::super::fees::agree(&home.wallet, home.wallet.path(), Some(TIP)).unwrap();
        home.store.ceilings().unwrap();
        assert_eq!(home.records(), before, "agreeing at each sync changes none");
        let mut more = Fees::default();
        more.spend.base = licash::amount::Msat::sats(3);
        assert_eq!(home.store.raise_ceilings(&[id], &more).unwrap(), 1);
        let raised = home.records();
        assert_ne!(raised[0].status, before[0].status);
        assert_eq!(raised[0].body, before[0].body);
        assert_eq!(home.store.raise_ceilings(&[id], &more).unwrap(), 0);
        assert_eq!(home.records(), raised);
    }

    #[test]
    fn a_record_restores_the_holder_into_a_wallet_of_the_same_seed_and_holds_it() {
        let (home, id) = Home::funded(opened_slim(), 5_000);
        home.store
            .fold(&id, &Txid::from_byte_array([6; 32]))
            .unwrap();
        home.store.funded_received(&id).unwrap();
        home.store.consent_to_exit("bcrt1qexit", 10).unwrap();
        let records = home.records();
        assert!(records[0].urgent);

        let there = Home::new(7);
        assert_eq!(there.import(&records), vec![Import::Imported(id)]);
        assert_eq!(
            there.store.state(&id).unwrap().0,
            home.store.state(&id).unwrap().0
        );
        let (was, now) = (home.contract(&id).unwrap(), there.contract(&id).unwrap());
        assert_eq!(now.fate, Some(Fate::Open));
        assert_eq!(
            (now.hub.clone(), now.deposit, now.value, now.price, now.cap),
            (was.hub.clone(), was.deposit, was.value, was.price, was.cap)
        );
        assert_eq!(
            (
                now.assert_height,
                now.close_height,
                now.since,
                now.created_at
            ),
            (
                was.assert_height,
                was.close_height,
                was.since,
                was.created_at
            )
        );
        assert_eq!(
            (now.phase, now.funding, now.folded, now.funded),
            (was.phase, was.funding, was.folded, was.funded)
        );
        assert!(now.funded_received);
        assert_eq!(there.store.exit_consent().unwrap(), None);
        assert_eq!(
            there.store.request_guard(&id).unwrap(),
            Some(super::super::store::RequestGuard::Restored)
        );
        there.store.confirm_unused(&id).unwrap();
        assert_eq!(there.store.request_guard(&id).unwrap(), None);
        assert_eq!(
            there.records(),
            records,
            "what is imported is exported alike"
        );
    }

    #[test]
    fn a_status_change_leaves_the_body_as_it_was() {
        let (home, id) = Home::funded(opened_slim(), 5_000);
        let before = home.records().remove(0);
        home.store.funded_received(&id).unwrap();
        home.store
            .fold(&id, &Txid::from_byte_array([6; 32]))
            .unwrap();
        let after = home.records().remove(0);
        assert_eq!(before.body, after.body);
        assert_ne!(before.status, after.status);
        assert_eq!(before.key, after.key);
    }

    #[test]
    fn a_record_is_refused_by_a_wallet_of_another_seed_and_below_funded() {
        let (home, id) = Home::funded(opened_slim(), 0);
        let records = home.records();
        let other = Home::new(8);
        let done = other.import(&records);
        assert!(
            matches!(&done[0], Import::Refused { reason, .. } if reason.contains("another seed")),
            "{done:?}"
        );
        assert!(other.contract(&id).is_none());

        let body = Body::decode(&records[0].body).unwrap();
        let started = Body {
            compact: opened_slim().started.clone(),
            ..body
        };
        let early = ContractRecord {
            body: started.encode(),
            ..records[0].clone()
        };
        let there = Home::new(7);
        let done = there.import(&[early]);
        assert!(
            matches!(&done[0], Import::Refused { reason, .. } if reason.contains("Funded")),
            "{done:?}"
        );
        assert!(there.contract(&id).is_none());

        let mut forged = records[0].clone();
        forged.key = [1; 32];
        assert!(matches!(there.import(&[forged])[0], Import::Refused { .. }));
        let mut cut = records[0].clone();
        cut.body.truncate(40);
        assert!(matches!(there.import(&[cut])[0], Import::Refused { .. }));
        assert!(there.store.list().unwrap().is_empty());
    }

    #[test]
    fn a_record_never_replaces_a_contract_kept_and_importing_again_changes_nothing() {
        let (home, id) = Home::funded(opened_slim(), 5_000);
        let records = home.records();
        let there = Home::new(7);
        there.keep(opened_slim(), 0);
        there
            .store
            .fold(&id, &Txid::from_byte_array([9; 32]))
            .unwrap();
        let kept = there.contract(&id).unwrap();
        assert_eq!(there.import(&records), vec![Import::AlreadyHeld(id)]);
        assert_eq!(there.contract(&id).unwrap(), kept);
        assert_eq!(there.store.request_guard(&id).unwrap(), None);
        assert_eq!(there.store.funded_of(&id).unwrap(), None);

        let fresh = Home::new(7);
        assert_eq!(fresh.import(&records), vec![Import::Imported(id)]);
        let once = fresh.contract(&id).unwrap();
        assert_eq!(fresh.import(&records), vec![Import::AlreadyHeld(id)]);
        assert_eq!(fresh.contract(&id).unwrap(), once);
    }

    #[test]
    fn funded_notes_the_status_says_were_received_are_not_owed_again() {
        use super::super::funded::unreceived;
        let (home, id) = Home::funded(opened_slim(), 5_000);
        let ctx = Context {
            tip: 0,
            trust: Trust::mock(),
        };
        let seed = home.wallet.contract_secrets().seed;
        let holder = Holder::load(&opened_slim().holder, &seed, &ctx).unwrap();
        let keyset = &holder.base().unwrap().parts().keyset;
        let owed = |h: &Home| {
            unreceived(&h.wallet, &h.store, &id, keyset, holder.funded_notes()).map(|n| n.len())
        };
        assert!(
            format!("{:#}", owed(&home).unwrap_err()).contains("not of this wallet's keys"),
            "notes not received are asked of the wallet"
        );
        home.store.funded_received(&id).unwrap();
        let records = home.records();
        let there = Home::new(7);
        there.import(&records);
        assert_eq!(owed(&there).unwrap(), 0);
        assert!(there.contract(&id).unwrap().funded_received);
    }

    fn bare_wallet(dir: &tempfile::TempDir) -> Wallet<Offline> {
        Wallet::create(
            &dir.path().join("wallet.sqlite"),
            &[7; 32],
            ChainProfile::Core30DefaultRegtest,
            Offline,
        )
        .unwrap()
    }

    fn restored(r: &ContractRecord) -> RestoredRecord {
        RestoredRecord {
            key: r.key,
            status: r.status.clone(),
            body: Some(r.body.clone()),
        }
    }

    #[test]
    fn records_are_published_only_where_the_wallet_has_contracts() {
        let dir = tempfile::tempdir().unwrap();
        let bare = bare_wallet(&dir);
        assert_eq!(publish(&bare, TIP).unwrap(), 0);
        assert!(Store::existing(bare.path()).unwrap().is_none());
        let (home, _) = Home::funded(opened_slim(), 0);
        assert_eq!(publish(&home.wallet, TIP).unwrap(), 1);
        assert_eq!(publish(&home.wallet, 504).unwrap(), 0);
    }

    #[test]
    fn restored_records_are_imported_or_told_and_no_store_is_made_for_none() {
        let dir = tempfile::tempdir().unwrap();
        let wallet = bare_wallet(&dir);
        assert_eq!(import_restored(&wallet, &[]), Brought::default());
        let lost = RestoredRecord {
            key: [2; 32],
            status: Vec::new(),
            body: None,
        };
        let brought = import_restored(&wallet, std::slice::from_ref(&lost));
        assert_eq!(
            brought,
            Brought {
                problems: vec!["contract record 02020202: no hub holds its body".to_owned()],
                ..Brought::default()
            }
        );
        assert!(Store::existing(wallet.path()).unwrap().is_none());
        let garbage = RestoredRecord {
            body: Some(vec![9; 40]),
            ..lost
        };
        let brought = import_restored(&wallet, &[garbage]);
        assert_eq!((brought.contracts, brought.recoveries), (0, 0));
        assert_eq!(brought.problems.len(), 1, "{:?}", brought.problems);
        assert!(brought.problems[0].starts_with("contract record 02020202: "));
    }

    #[test]
    fn a_funded_contract_restored_is_one_contract_held_and_again_none() {
        let (home, id) = Home::funded(opened_slim(), 5_000);
        let found: Vec<_> = home.records().iter().map(restored).collect();
        let dir = tempfile::tempdir().unwrap();
        let there = bare_wallet(&dir);
        let brought = import_restored(&there, &found);
        assert_eq!(
            brought,
            Brought {
                contracts: 1,
                ..Brought::default()
            }
        );
        assert_eq!(super::super::list(there.path()).unwrap()[0].id, id);
        assert_eq!(import_restored(&there, &found), Brought::default());
    }

    #[test]
    fn a_status_of_more_than_the_most_is_refused_by_the_reader_as_by_the_writer() {
        let padded = |n: usize| {
            let mut w = Writer(vec![STATUS_VERSION, 0, 0]);
            let mut fees = b"{}".to_vec();
            fees.resize(n - 3 - 4 - 1, b' ');
            w.blob(&fees);
            w.0.push(0);
            assert_eq!(w.0.len(), n);
            w.0
        };
        let most = Status::decode(&padded(STATUS_MAX)).unwrap();
        assert_eq!(most.fees, Fees::default());
        let err = Status::decode(&padded(STATUS_MAX + 1)).err().unwrap();
        assert_eq!(err.to_string(), "a status of 4097 bytes, more than 4096");
    }

    #[test]
    fn imports_are_counted_and_refusals_told() {
        let mut brought = Brought::default();
        brought.tally(&[
            Import::Imported([1; 32]),
            Import::Imported([2; 32]),
            Import::AlreadyHeld([3; 32]),
            Import::RecoveryImported([1; 32]),
            Import::RecoveryAlreadyHeld([2; 32]),
            Import::Refused {
                key: [4; 32],
                reason: "its body".into(),
            },
        ]);
        assert_eq!(
            brought,
            Brought {
                contracts: 2,
                recoveries: 1,
                problems: vec!["contract record 04040404: its body".into()],
            }
        );
    }
}
