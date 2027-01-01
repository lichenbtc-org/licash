//! Automatic backups: the wallet written, encrypted, to a folder the user
//! chose, which a sync tool (Syncthing, Nextcloud) carries off the phone.
//!
//! Every file is written once under a name of its own and never changed,
//! so a sync tool never sees a file replaced in part nor two versions of
//! one:
//!
//! - `s-<generation>-<writer>.lcb`: a snapshot, all the wallet holds but
//!   the contract states of 64 KiB or more, which it names. Generations
//!   rise; the newest three of this install are kept.
//! - `b-<name>.lcb`: one such state, named by a keyed hash of its bytes,
//!   written once however many snapshots name it. A contract's state is
//!   megabytes that do not compress; the rest is what changes.
//!
//! Each is sealed with XChaCha20-Poly1305 under a key of the seed and the
//! network, its header (magic, version, kind, folder id, generation,
//! writer) authenticated with it: a file cut short, of another wallet or
//! renamed is refused whole. The folder is `Licash-<id>`, `id` of the seed
//! and network too, telling nothing of the wallet.
//!
//! The app copies what it is handed from an outbox into the folder, then
//! deletes what it is told: this side alone decides, and records what it
//! wrote in `autobackup.json` beside the wallet's files before any file is
//! written. No record (a wallet backed up for the first time, or restored)
//! is a new writer, which deletes nothing it did not write.
//!
//! Blobs are named by the seed and the state alone: two installs of one
//! wallet write the same blob once, and either may name it. A blob is
//! deleted only once no snapshot in the folder names it, of this install
//! or another: the app copies the snapshots of other installs it has not
//! read yet ([`Wallet::backup_unread`]) for it to read the blobs they name,
//! and while one of them cannot be read, none is deleted.
//!
//! The same run is made for a second target, a directory the phone's own
//! backup (Google's, the ROM's, a device transfer) carries: its record is
//! `autobackup-system.json`, so its generations and what it published are
//! its own. That directory holds this install's files alone: whatever else
//! is in it (a restored phone's older files) is deleted by the next run.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{anyhow, ensure, Context as _, Result};
use licash_wallet::Phrase;
use rand_core::{OsRng, RngCore};
use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    backup::{self, failed},
    wallet_file, Wallet,
};
// The format of the files, which the browser's wallet reads and writes too.
use crate::snapshot::{
    pack, parse_snapshot, sealed_len, snapshot_name, Detached, Keys, Manifest, BLOB, FORMAT,
    HEADER, KIND, MOST, NONCE, SEALED_MOST, SNAPSHOT, TAG,
};
use crate::{LicashError, Network, TorClient};
// What the tests below read of the format.
#[cfg(test)]
use crate::snapshot::{MOST_GENERATION, VERSION};

impl Keys {
    /// `plain` sealed under a nonce drawn now.
    fn seal(&self, kind: u8, generation: u64, writer: [u8; 4], plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE];
        OsRng.fill_bytes(&mut nonce);
        self.seal_with(kind, generation, writer, nonce, plain)
    }
}

/// A contract state this long or longer is a blob of its own.
const DETACH_AT: usize = 64 * 1024;
/// Snapshots of this install kept in the folder.
const KEEP: usize = 3;
/// A backup unchanged this long is written again: proof it is current.
const REFRESH_SECS: u64 = 24 * 3600;
/// Where an automatic backup is written, each with a record of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// The folder the user chose, shared with other installs.
    Folder,
    /// A directory of this app's files for the system's backup.
    System,
}

impl Target {
    fn record(self) -> &'static str {
        match self {
            Self::Folder => "autobackup.json",
            Self::System => "autobackup-system.json",
        }
    }
}
/// Rows that change as Bitcoin is looked through, and are found again by
/// looking again: a change of theirs alone is no reason for a backup.
const SCANNING: [&str; 2] = ["silent_scan", "silent_blocks"];
/// Tables of contract states (`state`, by `id`), detached when large.
const DETACHABLE: [&str; 2] = ["contracts", "contract_recoveries"];

/// What to do about an automatic backup now.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackupStep {
    /// Nothing changed since the last one published: nothing to write.
    Unchanged,
    /// Contract work is under way: try again soon, the change still due.
    Busy,
    /// Copy `write` from the outbox into the folder, then delete `delete`
    /// from it, then call [`Wallet::backup_published`].
    Write { run: BackupRun },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct BackupRun {
    /// The folder's name, in the folder the user chose.
    pub folder: String,
    pub generation: u64,
    /// File names in the outbox, to write under the same names, any file of
    /// that name there replaced: blobs first, the snapshot last.
    pub write: Vec<String>,
    /// File names to delete from the folder once all are written.
    pub delete: Vec<String>,
}

/// A file in the backup folder as the app lists it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct FolderFile {
    pub name: String,
    /// Its length, if the folder tells.
    pub bytes: Option<u64>,
}

/// The newest backup a folder holds that restores whole.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct BackupFound {
    pub generation: u64,
    /// When it was made, in seconds since the epoch.
    pub made_at: u64,
    /// Newer snapshots there that do not restore, perhaps not yet synced
    /// in full or of a newer app: the user is told before an older one is
    /// used.
    pub newer_unusable: u32,
    /// The phones whose snapshots are there: more than one, the newest
    /// need not be the fullest.
    pub writers: u32,
}

/// The name of the folder the backups of the wallet of `phrase` on
/// `network` are in, inside the one the user chose.
#[uniffi::export]
pub fn backup_folder_name(phrase: String, network: Network) -> Result<String, LicashError> {
    let seed = Phrase::parse(&phrase)?.seed();
    Ok(Keys::of(&seed, network.profile().name()).folder())
}

/// The most bytes a file of a backup folder takes: one larger is none of a
/// backup's, never to be copied whole to look for one.
#[uniffi::export]
pub fn backup_file_most() -> u64 {
    SEALED_MOST as u64
}

/// The newest backup in `files`, a copy of the folder's files, of the
/// wallet of `phrase` on `network`: none if none restores.
#[uniffi::export]
pub fn find_backup(
    phrase: String,
    network: Network,
    files: String,
) -> Result<Option<BackupFound>, LicashError> {
    let seed = Phrase::parse(&phrase)?.seed();
    let keys = Keys::of(&seed, network.profile().name());
    let files = Path::new(&files);
    let mut newer_unusable = 0;
    let found = snapshots(&keys, files).map_err(failed)?;
    let writers = found.iter().map(|s| s.2).collect::<BTreeSet<_>>().len() as u32;
    for (generation, name, _) in found {
        let scratch = tempfile::Builder::new()
            .prefix(".restore-check-")
            .tempdir_in(files)
            .map_err(LicashError::failed)?;
        match unpacked(&keys, files, &name, network, scratch.path()) {
            Ok(manifest) => {
                return Ok(Some(BackupFound {
                    generation,
                    made_at: manifest.made_at,
                    newer_unusable,
                    writers,
                }));
            }
            Err(e) => {
                tracing::warn!(name, "a backup that does not restore: {e:#}");
                newer_unusable += 1;
            }
        }
    }
    Ok(None)
}

#[uniffi::export]
impl Wallet {
    /// The folder its backups are in, inside the one the user chose.
    pub fn backup_folder(&self) -> Result<String, LicashError> {
        let seed = self.wallet.backup_seed()?;
        Ok(Keys::of(&seed, self.wallet.network().name()).folder())
    }

    /// What changes whenever the wallet's files do, cheap to read: when it
    /// differs from the last, a backup may be due. Not all changes make
    /// one ([`Wallet::prepare_backup`] tells).
    pub fn backup_stamp(&self) -> String {
        let mut stamp = String::new();
        for name in [
            "wallet.sqlite",
            "wallet.sqlite-wal",
            "app.json",
            "contacts.json",
            "contracts-change",
        ] {
            if let Ok(m) = fs::metadata(self.dir.join(name)) {
                let at = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                stamp.push_str(&format!("{name}:{}:{at};", m.len()));
            }
        }
        stamp
    }

    /// An automatic backup made in `outbox` (emptied first) if the wallet
    /// changed since the last published one, or that one is a day old, or
    /// if `force`; `present` is what the folder holds now.
    /// `present` is what the folder holds now, and `others` a directory of
    /// copies of the snapshots [`Wallet::backup_unread`] named, as many as
    /// the app could copy.
    pub fn prepare_backup(
        &self,
        outbox: String,
        present: Vec<FolderFile>,
        force: bool,
        others: String,
    ) -> Result<BackupStep, LicashError> {
        let Ok(_contracts) = self.contracting.try_lock() else {
            return Ok(BackupStep::Busy);
        };
        let dirs = (Path::new(&outbox), Path::new(&others));
        self.prepare(Target::Folder, dirs, &present, force, now())
            .map_err(failed)
    }

    /// [`Wallet::prepare_backup`] for the directory the system's backup
    /// carries, which holds this install's files alone and has a record of
    /// its own: a file there that is not this install's newest is to be
    /// deleted. Its run is published with [`Wallet::system_backup_published`].
    pub fn prepare_system_backup(
        &self,
        outbox: String,
        present: Vec<FolderFile>,
        force: bool,
    ) -> Result<BackupStep, LicashError> {
        let Ok(_contracts) = self.contracting.try_lock() else {
            return Ok(BackupStep::Busy);
        };
        let outbox = Path::new(&outbox);
        self.prepare(Target::System, (outbox, outbox), &present, force, now())
            .map_err(failed)
    }

    /// The snapshots of other installs in the folder, of `present`, whose
    /// blobs this one has not read yet: copied for
    /// [`Wallet::prepare_backup`], which deletes no blob they name.
    pub fn backup_unread(&self, present: Vec<FolderFile>) -> Result<Vec<String>, LicashError> {
        let record = Record::load(&self.dir, Target::Folder).map_err(failed)?;
        Ok(present
            .into_iter()
            .map(|f| f.name)
            .filter(|n| record.another_install(n) && !record.others.contains_key(n))
            .collect())
    }

    /// The backup of `generation` is in the folder whole: the next is made
    /// only once the wallet changes.
    pub fn backup_published(&self, generation: u64) -> Result<(), LicashError> {
        self.published(Target::Folder, generation)
    }

    /// The system backup directory holds the backup of `generation` whole.
    pub fn system_backup_published(&self, generation: u64) -> Result<(), LicashError> {
        self.published(Target::System, generation)
    }
    /// Install the backup of `generation` (as `find_backup` found it) from
    /// `files`, a copy of its folder's files, into `dir`, a wallet of
    /// `phrase` on `network`: never over a wallet there. The caller must warn against
    /// keeping two wallet copies live.
    #[uniffi::constructor]
    pub fn from_backup(
        dir: String,
        phrase: String,
        network: Network,
        files: String,
        generation: u64,
        tor: Option<Arc<TorClient>>,
    ) -> Result<Arc<Self>, LicashError> {
        let dir = std::path::PathBuf::from(dir);
        let install = || -> Result<()> {
            let seed = Phrase::parse(&phrase)?.seed();
            let keys = Keys::of(&seed, network.profile().name());
            let files = Path::new(&files);
            let (_, name, _) = snapshots(&keys, files)?
                .into_iter()
                .find(|(g, _, _)| *g == generation)
                .context("no backup of that generation there")?;
            let staged = backup::staging(&dir)?;
            // Sealed under a key of the seed: this wallet's.
            let manifest = unpacked(&keys, files, &name, network, staged.path())?;
            backup::install(&dir, staged, &manifest.network)?;
            tracing::info!(
                generation,
                made_at = manifest.made_at,
                "wallet restored from a backup"
            );
            Ok(())
        };
        install().map_err(failed)?;
        Self::open(dir.display().to_string(), tor)
    }
}

impl Wallet {
    fn published(&self, target: Target, generation: u64) -> Result<(), LicashError> {
        let mut record = Record::load(&self.dir, target).map_err(failed)?;
        let Some(pending) = record.pending.take() else {
            return Err(LicashError::invalid("no backup under way"));
        };
        if pending.generation != generation {
            return Err(LicashError::invalid("not the backup under way"));
        }
        record.digest = Some(pending.digest);
        record.published_at = pending.made_at;
        for s in &mut record.snapshots {
            if s.generation == generation {
                s.published = true;
            }
        }
        let published = record.snapshots.iter().filter(|s| s.published).count();
        let mut drop = published.saturating_sub(KEEP);
        record.snapshots.retain(|s| {
            let gone = s.published && drop > 0;
            drop -= usize::from(gone);
            !gone
        });
        record.save(&self.dir, target).map_err(failed)?;
        tracing::info!(generation, ?target, "backup published");
        Ok(())
    }

    fn prepare(
        &self,
        target: Target,
        (outbox, others): (&Path, &Path),
        present: &[FolderFile],
        force: bool,
        now_ms: u64,
    ) -> Result<BackupStep> {
        let seed = self.wallet.backup_seed()?;
        let network = self.wallet.network().name();
        let keys = Keys::of(&seed, network);
        let mut record = Record::load(&self.dir, target)?;
        let writer = record.writer()?;
        let present: BTreeMap<&str, Option<u64>> =
            present.iter().map(|f| (f.name.as_str(), f.bytes)).collect();
        // The blobs other installs' snapshots name, each read once whether
        // or not a backup is due: a blob perhaps named by one unread is
        // deleted by none.
        let cached = record.others.clone();
        let mut unread = Vec::new();
        for file in present.keys() {
            if target == Target::System
                || !record.another_install(file)
                || record.others.contains_key(*file)
            {
                continue;
            }
            match named_blobs(&keys, &others.join(file)) {
                Ok(blobs) => {
                    record.others.insert((*file).to_owned(), blobs);
                }
                Err(e) => {
                    tracing::warn!(
                        file,
                        "another install's snapshot not read, no old state deleted: {e:#}"
                    );
                    unread.push(*file);
                }
            }
        }
        record
            .others
            .retain(|n, _| present.contains_key(n.as_str()));
        let others_changed = record.others != cached;

        let snap = tempfile::Builder::new()
            .prefix(".wallet-autobackup-")
            .tempdir_in(self.dir.parent().context("no wallet parent")?)?;
        let snapshot = Snapshot::take(self, snap.path())?;
        let digest = snapshot.digest()?;
        let fresh = record.published_at / 1000 + REFRESH_SECS > now_ms / 1000;
        // The last published still there whole, as far as the folder tells:
        // a folder emptied or changed is written to again.
        let held = record
            .snapshots
            .iter()
            .rev()
            .find(|s| s.published)
            .is_some_and(|s| {
                present.contains_key(s.name.as_str())
                    && s.blobs.iter().all(|b| present.contains_key(b.as_str()))
            });
        if !force && record.digest.as_deref() == Some(digest.as_str()) && fresh && held {
            if others_changed {
                record.save(&self.dir, target)?;
            }
            return Ok(BackupStep::Unchanged);
        }

        let highest = present
            .keys()
            .filter_map(|n| parse_snapshot(n))
            .map(|(g, _)| g)
            .max()
            .unwrap_or(0);
        let generation = now_ms
            .max(record.generation.saturating_add(1))
            .max(highest + 1);
        let name = snapshot_name(generation, &writer);
        let mut blobs = Vec::new();
        let mut write = Vec::new();
        for d in &snapshot.detached {
            let sha: [u8; 32] = hex::decode(&d.sha256)?
                .try_into()
                .map_err(|_| anyhow!("a digest"))?;
            let blob = keys.blob_name(&sha);
            // Of a length unknown, taken as whole: never deleted to be
            // written again, which a failure would leave missing.
            let whole = match present.get(blob.as_str()) {
                Some(Some(bytes)) => *bytes == sealed_len(d.bytes),
                Some(None) => true,
                None => false,
            };
            if !whole {
                write.push(blob.clone());
                record.wrote.insert(blob.clone());
            }
            blobs.push(blob);
        }
        // Recorded before any file is written: an interrupted run never
        // reuses its generation, and what it wrote is known as its own.
        record.generation = generation;
        record.pending = Some(Pending {
            generation,
            digest: digest.clone(),
            made_at: now_ms,
        });
        record.snapshots.retain(|s| s.published);
        record.snapshots.push(Written {
            generation,
            name: name.clone(),
            blobs: blobs.clone(),
            published: false,
        });
        record.save(&self.dir, target)?;

        fs::create_dir_all(outbox)?;
        for entry in fs::read_dir(outbox)? {
            let path = entry?.path();
            if path.is_file() {
                fs::remove_file(path)?;
            }
        }
        for (d, blob) in snapshot.detached.iter().zip(&blobs) {
            if write.contains(blob) {
                let sealed = keys.seal(BLOB, 0, [0; 4], &snapshot.states[&d.key()])?;
                fs::write(outbox.join(blob), sealed)?;
            }
        }
        let plain = snapshot.archive(network, generation, now_ms / 1000)?;
        fs::write(
            outbox.join(&name),
            keys.seal(SNAPSHOT, generation, writer, &plain)?,
        )?;
        write.push(name.clone());

        // Kept: the newest published snapshots of this install, and this.
        let kept: Vec<&Written> = record.snapshots.iter().rev().take(KEEP).collect();
        let named: BTreeSet<String> = kept.iter().flat_map(|s| s.blobs.clone()).collect();
        let kept_names: BTreeSet<String> = kept.iter().map(|s| s.name.clone()).collect();
        let elsewhere: BTreeSet<&str> = record
            .others
            .values()
            .flatten()
            .map(String::as_str)
            .collect();
        let mine = hex::encode(writer);
        let mut delete = Vec::new();
        for file in present.keys() {
            let private = target == Target::System;
            let stale_snapshot = parse_snapshot(file)
                .is_some_and(|(_, w)| (private || w == mine) && !kept_names.contains(*file));
            let stale_blob = (private && file.starts_with("b-") || record.wrote.contains(*file))
                && !named.contains(*file)
                && !elsewhere.contains(file)
                && unread.is_empty();
            if stale_snapshot || stale_blob {
                delete.push((*file).to_owned());
            }
        }
        // What it wrote and is gone from the folder is no longer its to
        // delete.
        record
            .wrote
            .retain(|b| present.contains_key(b.as_str()) || write.contains(b));
        record.save(&self.dir, target)?;
        Ok(BackupStep::Write {
            run: BackupRun {
                folder: keys.folder(),
                generation,
                write,
                delete,
            },
        })
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The snapshots of `keys` in `files`, newest first, by their headers
/// whatever their names: generation, name and writer.
fn snapshots(keys: &Keys, files: &Path) -> Result<Vec<(u64, String, [u8; 4])>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(files)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let mut head = [0u8; HEADER + NONCE + TAG];
        let Ok(mut file) = fs::File::open(entry.path()) else {
            continue;
        };
        if file.read_exact(&mut head).is_err() {
            continue;
        }
        if let Some((SNAPSHOT, generation, writer)) = keys.peek(&head) {
            if let Some(name) = entry.file_name().to_str() {
                found.push((generation, name.to_owned(), writer));
            }
        }
    }
    found.sort_by(|a, b| b.cmp(a));
    Ok(found)
}

/// The snapshot `name` in `files` unpacked `to`, its contract states put
/// back from their blobs: an error unless all of it holds.
fn unpacked(
    keys: &Keys,
    files: &Path,
    name: &str,
    network: Network,
    to: &Path,
) -> Result<Manifest> {
    let bytes = read_most(&files.join(name))?;
    let opened = keys.open(&bytes)?;
    ensure!(opened.kind == SNAPSHOT, "not a snapshot");
    let tar = flate2::read::GzDecoder::new(opened.plain.as_slice());
    let (manifest, actual) = backup::unpack(tar.take(backup::MAX_BYTES), to)?;
    let manifest: Manifest = serde_json::from_slice(&manifest)?;
    ensure!(
        manifest.kind == KIND && manifest.format == FORMAT,
        "a backup of a newer version of the app"
    );
    ensure!(
        manifest.network == network.profile().name() && manifest.generation == opened.generation,
        "a snapshot whose header and contents disagree"
    );
    ensure!(
        actual.contains_key("wallet.sqlite") && manifest.files == actual,
        "a snapshot's files are not as it lists them"
    );
    let db = Connection::open(wallet_file(to))?;
    for d in &manifest.detached {
        ensure!(DETACHABLE.contains(&d.table.as_str()), "an unknown table");
        let sha: [u8; 32] = hex::decode(&d.sha256)?
            .try_into()
            .map_err(|_| anyhow!("a digest"))?;
        let blob = keys.open(&read_most(&files.join(keys.blob_name(&sha)))?)?;
        ensure!(
            blob.kind == BLOB
                && blob.plain.len() as u64 == d.bytes
                && Sha256::digest(&blob.plain)[..] == sha[..],
            "a contract's state that is not the one named"
        );
        let changed = db.execute(
            &format!("UPDATE {} SET state = ?1 WHERE id = ?2", d.table),
            rusqlite::params![blob.plain, hex::decode(&d.id)?],
        )?;
        ensure!(changed == 1, "a contract's state of no contract");
    }
    drop(db);
    Ok(manifest)
}

/// The blobs the snapshot at `path` names, from its manifest alone.
fn named_blobs(keys: &Keys, path: &Path) -> Result<Vec<String>> {
    let opened = keys.open(&read_most(path)?)?;
    ensure!(opened.kind == SNAPSHOT, "not a snapshot");
    let tar = flate2::read::GzDecoder::new(opened.plain.as_slice());
    let mut archive = tar::Archive::new(tar.take(backup::MAX_BYTES));
    for entry in archive.entries()? {
        let entry = entry?;
        if entry.path()? != Path::new("manifest.json") {
            continue;
        }
        let mut bytes = Vec::new();
        entry.take(4 * 1024 * 1024).read_to_end(&mut bytes)?;
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        ensure!(
            manifest.kind == KIND && manifest.format == FORMAT,
            "a backup of a newer version of the app"
        );
        return manifest
            .detached
            .iter()
            .map(|d| {
                let sha: [u8; 32] = hex::decode(&d.sha256)?
                    .try_into()
                    .map_err(|_| anyhow!("a digest"))?;
                Ok(keys.blob_name(&sha))
            })
            .collect();
    }
    Err(anyhow!("a snapshot without its manifest"))
}

fn read_most(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path).with_context(|| format!("{} missing", path.display()))?;
    let mut bytes = Vec::new();
    file.take((SEALED_MOST + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= SEALED_MOST, "too large");
    Ok(bytes)
}

/// The wallet's files copied, its large contract states set apart.
struct Snapshot<'a> {
    dir: &'a Path,
    /// Each file but the database, by its name in the archive.
    files: Vec<String>,
    detached: Vec<Detached>,
    states: BTreeMap<(String, String), Vec<u8>>,
}

impl<'a> Snapshot<'a> {
    fn take(wallet: &Wallet, dir: &'a Path) -> Result<Self> {
        wallet.wallet.backup_to(&wallet_file(dir))?;
        let mut files = Vec::new();
        for name in ["app.json", "contacts.json", "contracts-change"] {
            let source = wallet.dir.join(name);
            if !source.exists() {
                continue;
            }
            ensure!(
                fs::symlink_metadata(&source)?.is_file(),
                "not a regular wallet state file"
            );
            fs::copy(&source, dir.join(name))?;
            if name.ends_with(".json") {
                serde_json::from_slice::<serde_json::Value>(&fs::read(dir.join(name))?)
                    .with_context(|| format!("{name} changed during backup"))?;
            }
            files.push(name.to_owned());
        }
        let mut legacy = Vec::new();
        backup::collect_contracts(&wallet.dir, Path::new("contracts"), &mut legacy)?;
        for name in legacy {
            let to = dir.join(&name);
            fs::create_dir_all(to.parent().context("no parent")?)?;
            fs::copy(wallet.dir.join(&name), to)?;
            files.push(name);
        }

        let db = Connection::open(wallet_file(dir))?;
        let (mut detached, mut states) = (Vec::new(), BTreeMap::new());
        for table in DETACHABLE {
            let exists: bool = db.query_row(
                "SELECT count(*) > 0 FROM sqlite_schema WHERE type = 'table' AND name = ?1",
                [table],
                |r| r.get(0),
            )?;
            if !exists {
                continue;
            }
            let mut rows = db.prepare(&format!(
                "SELECT id, state FROM {table} WHERE length(state) >= ?1 ORDER BY id"
            ))?;
            let large = rows
                .query_map([DETACH_AT as i64], |r| {
                    Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(rows);
            for (id, state) in large {
                ensure!(
                    state.len() <= MOST,
                    "a contract's state too large to back up"
                );
                let d = Detached {
                    table: table.to_owned(),
                    id: hex::encode(&id),
                    sha256: hex::encode(Sha256::digest(&state)),
                    bytes: state.len() as u64,
                };
                db.execute(
                    &format!("UPDATE {table} SET state = x'' WHERE id = ?1"),
                    [&id],
                )?;
                states.insert(d.key(), state);
                detached.push(d);
            }
        }
        Ok(Self {
            dir,
            files,
            detached,
            states,
        })
    }

    /// Of all that is worth a backup: every row but those of looking
    /// through Bitcoin, in no order of storage, and the other files.
    fn digest(&self) -> Result<String> {
        let db =
            Connection::open_with_flags(wallet_file(self.dir), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut names = db.prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let mut tables = names
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(names);
        tables.retain(|t| {
            let t = t.as_str();
            !SCANNING.contains(&t)
                && !super::samples::TABLES.contains(&t)
                && !crate::block_times::TABLES.contains(&t)
        });
        let mut all = Sha256::new();
        for table in tables {
            let mut stmt =
                db.prepare(&format!("SELECT * FROM \"{}\"", table.replace('"', "\"\"")))?;
            let columns = stmt.column_count();
            let mut rows = stmt.query([])?;
            let mut hashes = Vec::new();
            while let Some(row) = rows.next()? {
                let mut h = Sha256::new();
                for i in 0..columns {
                    match row.get_ref(i)? {
                        ValueRef::Null => h.update([0]),
                        ValueRef::Integer(n) => {
                            h.update([1]);
                            h.update(n.to_le_bytes());
                        }
                        ValueRef::Real(f) => {
                            h.update([2]);
                            h.update(f.to_bits().to_le_bytes());
                        }
                        ValueRef::Text(b) | ValueRef::Blob(b) => {
                            h.update([3]);
                            h.update((b.len() as u64).to_le_bytes());
                            h.update(b);
                        }
                    }
                }
                hashes.push(<[u8; 32]>::from(h.finalize()));
            }
            hashes.sort_unstable();
            all.update((table.len() as u64).to_le_bytes());
            all.update(table.as_bytes());
            all.update((hashes.len() as u64).to_le_bytes());
            for h in hashes {
                all.update(h);
            }
        }
        all.update(serde_json::to_vec(&self.detached)?);
        for name in &self.files {
            all.update((name.len() as u64).to_le_bytes());
            all.update(name.as_bytes());
            all.update(Sha256::digest(fs::read(self.dir.join(name))?));
        }
        Ok(hex::encode(all.finalize()))
    }

    /// The snapshot as a gzipped tar, its manifest in it.
    fn archive(&self, network: &str, generation: u64, made_at: u64) -> Result<Vec<u8>> {
        // What the copy holds of rows deleted since is not backed up.
        Connection::open(wallet_file(self.dir))?.execute_batch("VACUUM")?;
        let mut names = vec!["wallet.sqlite".to_owned()];
        names.extend(self.files.iter().cloned());
        let mut files = Vec::new();
        for name in names {
            files.push((name.clone(), fs::read(self.dir.join(&name))?));
        }
        pack(&files, network, generation, made_at, self.detached.clone())
    }
}

/// What this install recorded of its automatic backups.
#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// Its 4 random bytes, in hex, naming the snapshots it writes.
    #[serde(default)]
    writer: String,
    /// The last generation it began.
    #[serde(default)]
    generation: u64,
    /// What the last snapshot published holds, and when it was made (ms).
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    published_at: u64,
    /// Its snapshots kept and the one under way, oldest first.
    #[serde(default)]
    snapshots: Vec<Written>,
    /// The blobs it wrote, so its own to delete once no snapshot of its
    /// names them.
    #[serde(default)]
    wrote: BTreeSet<String>,
    #[serde(default)]
    pending: Option<Pending>,
    /// The blobs each snapshot of another install in the folder names, by
    /// its name: read once, as its file never changes.
    #[serde(default)]
    others: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize, Deserialize)]
struct Written {
    generation: u64,
    name: String,
    blobs: Vec<String>,
    published: bool,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    generation: u64,
    digest: String,
    made_at: u64,
}

impl Record {
    /// This install's record of `target`; none, or one unreadable, is a new
    /// writer's.
    fn load(dir: &Path, target: Target) -> Result<Self> {
        let path = dir.join(target.record());
        let record = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("an unreadable backup record, begun anew: {e}");
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(record)
    }

    /// Whether `name` is a snapshot of another install than this one.
    fn another_install(&self, name: &str) -> bool {
        parse_snapshot(name).is_some_and(|(_, w)| w != self.writer)
    }

    fn writer(&mut self) -> Result<[u8; 4]> {
        if let Ok(Ok(w)) = hex::decode(&self.writer).map(<[u8; 4]>::try_from) {
            return Ok(w);
        }
        let mut w = [0u8; 4];
        OsRng.fill_bytes(&mut w);
        self.writer = hex::encode(w);
        // A new writer deletes nothing another wrote.
        self.snapshots.clear();
        self.wrote.clear();
        Ok(w)
    }

    fn save(&self, dir: &Path, target: Target) -> Result<()> {
        let path = dir.join(target.record());
        let tmp = dir.join(format!("{}.new", target.record()));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.sync_all()?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{fixtures as archives, MAX_FILES};

    fn wallet(dir: &Path) -> Arc<Wallet> {
        Wallet::create(dir.display().to_string(), Network::Regtest, 42, None).unwrap()
    }

    /// The folder as the app keeps it: what a run writes copied in, what
    /// it deletes deleted.
    fn publish(w: &Wallet, outbox: &Path, folder: &Path, at: u64) -> Option<BackupRun> {
        let present = listing(folder);
        let others = outbox.with_extension("others");
        let _ = fs::remove_dir_all(&others);
        fs::create_dir_all(&others).unwrap();
        for name in w.backup_unread(present.clone()).unwrap() {
            fs::copy(folder.join(&name), others.join(&name)).unwrap();
        }
        let BackupStep::Write { run } = w
            .prepare(Target::Folder, (outbox, &others), &present, false, at)
            .unwrap()
        else {
            return None;
        };
        for name in &run.write {
            fs::copy(outbox.join(name), folder.join(name)).unwrap();
        }
        for name in &run.delete {
            fs::remove_file(folder.join(name)).unwrap();
        }
        w.backup_published(run.generation).unwrap();
        Some(run)
    }

    fn listing(folder: &Path) -> Vec<FolderFile> {
        fs::read_dir(folder)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                FolderFile {
                    name: e.file_name().into_string().unwrap(),
                    bytes: Some(e.metadata().unwrap().len()),
                }
            })
            .collect()
    }

    fn names(folder: &Path) -> BTreeSet<String> {
        listing(folder).into_iter().map(|f| f.name).collect()
    }

    const DAY_MS: u64 = REFRESH_SECS * 1000;

    #[test]
    fn a_changed_wallet_is_backed_up_once_and_restores_with_its_contract_states() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let original = wallet(&dir.path().join("original"));
        let phrase = original.backup_phrase().unwrap();
        // A contract whose state is large: a blob of its own.
        licash_contracts::holder::seed_contract(
            &wallet_file(&original.dir),
            "http://hub.example",
            &licash_api::Fees::default(),
        )
        .unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7919 % 251) as u8).collect();
        let db = Connection::open(wallet_file(&original.dir)).unwrap();
        db.execute("UPDATE contracts SET state = ?1", [&big])
            .unwrap();
        drop(db);

        let at = 1_800_000_000_000;
        let first = publish(&original, &outbox, &folder, at).unwrap();
        assert_eq!(first.generation, at);
        assert_eq!(first.write.len(), 2, "a blob and the snapshot");
        assert!(first.write[0].starts_with("b-") && first.write[1].starts_with("s-"));
        // The snapshot holds no contract state: the blob does.
        let snapshot = fs::metadata(folder.join(&first.write[1])).unwrap().len();
        assert!(snapshot < 100_000, "{snapshot}");
        // Nothing changed: nothing written; looking through Bitcoin is no change.
        assert!(publish(&original, &outbox, &folder, at + 1).is_none());
        original.wallet.watch_silent(None, 100).unwrap();
        assert!(publish(&original, &outbox, &folder, at + 2).is_none());
        // A day on, written again, the blob not.
        let again = publish(&original, &outbox, &folder, at + DAY_MS).unwrap();
        assert_eq!(again.write.len(), 1);
        // A change: a new snapshot, still with the blob.
        fs::write(original.dir.join("contacts.json"), b"[]").unwrap();
        let changed = publish(&original, &outbox, &folder, at + DAY_MS + 1).unwrap();
        assert_eq!(changed.write.len(), 1);
        assert!(changed.delete.is_empty(), "three kept");
        // A fourth: the oldest snapshot goes, the blob still named stays.
        fs::write(original.dir.join("contacts.json"), b"[ ]").unwrap();
        let fourth = publish(&original, &outbox, &folder, at + DAY_MS + 2).unwrap();
        assert_eq!(fourth.delete, vec![first.write[1].clone()]);
        assert_eq!(names(&folder).len(), 4);

        // Restored from the folder alone, by the phrase.
        let found = find_backup(
            phrase.clone(),
            Network::Regtest,
            folder.display().to_string(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.generation, fourth.generation);
        assert_eq!((found.newer_unusable, found.writers), (0, 1));
        assert_eq!(found.made_at, fourth.generation / 1000);
        let restored = Wallet::from_backup(
            dir.path().join("restored").display().to_string(),
            phrase.clone(),
            Network::Regtest,
            folder.display().to_string(),
            found.generation,
            None,
        )
        .unwrap();
        assert_eq!(restored.wallet.address(), original.wallet.address());
        assert_eq!(
            fs::read(restored.dir.join("contacts.json")).unwrap(),
            b"[ ]"
        );
        let state: Vec<u8> = Connection::open(wallet_file(&restored.dir))
            .unwrap()
            .query_row("SELECT state FROM contracts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state, big);
        // The folder's name tells the wallet's, and nothing of it.
        assert_eq!(
            backup_folder_name(phrase.clone(), Network::Regtest).unwrap(),
            first.folder
        );
        assert_eq!(original.backup_folder().unwrap(), first.folder);
        assert!(first.folder.starts_with("Licash-") && first.folder.len() == 7 + 16);
        // Its blob gone, no snapshot restores.
        fs::remove_file(folder.join(&first.write[0])).unwrap();
        assert_eq!(
            find_backup(phrase, Network::Regtest, folder.display().to_string()).unwrap(),
            None
        );
    }

    #[test]
    fn balance_samples_are_in_a_backup_and_restored_but_are_no_reason_for_one() {
        use super::super::samples;
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let original = wallet(&dir.path().join("original"));
        let phrase = original.backup_phrase().unwrap();
        let path = wallet_file(&original.dir);
        let held = |notes_msat| crate::Balance {
            notes_msat,
            ..crate::Balance::default()
        };
        let at = 1_800_000_000_000;
        samples::record(&path, &held(10), 100).unwrap();
        assert!(publish(&original, &outbox, &folder, at).is_some());
        // A sample alone is no change worth a backup.
        samples::record(&path, &held(20), 5_000).unwrap();
        assert!(publish(&original, &outbox, &folder, at + 1).is_none());
        // Written with the day's, it is in the snapshot.
        let day = publish(&original, &outbox, &folder, at + DAY_MS).unwrap();
        let found = find_backup(
            phrase.clone(),
            Network::Regtest,
            folder.display().to_string(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.generation, day.generation);
        let restored = Wallet::from_backup(
            dir.path().join("restored").display().to_string(),
            phrase,
            Network::Regtest,
            folder.display().to_string(),
            found.generation,
            None,
        )
        .unwrap();
        let kept = samples::read(&wallet_file(&restored.dir)).unwrap().unwrap();
        assert_eq!(
            kept.iter()
                .map(|s| (s.at, s.balance.notes_msat))
                .collect::<Vec<_>>(),
            vec![(100, 10), (5_000, 20)]
        );
        // A wallet restored from one made before samples has none, and
        // makes none until the app writes one.
        let plain = wallet(&dir.path().join("plain"));
        assert_eq!(samples::read(&wallet_file(&plain.dir)).unwrap(), None);
    }

    #[test]
    fn block_times_learned_are_no_reason_for_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let original = wallet(&dir.path().join("original"));
        let path = wallet_file(&original.dir);
        let at = 1_800_000_000_000;
        // The first time written makes the component, which is a change.
        crate::block_times::record(&path, &[(100, 1_700_000_000)].into()).unwrap();
        assert!(publish(&original, &outbox, &folder, at).is_some());
        crate::block_times::record(&path, &[(101, 1_700_000_600)].into()).unwrap();
        assert!(publish(&original, &outbox, &folder, at + 1).is_none());
    }

    #[test]
    fn a_snapshot_cut_short_or_missing_its_blob_is_passed_over_for_an_older_one() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let original = wallet(&dir.path().join("original"));
        let phrase = original.backup_phrase().unwrap();
        let older = publish(&original, &outbox, &folder, 1_000).unwrap();
        fs::write(original.dir.join("contacts.json"), b"[]").unwrap();
        let newer = publish(&original, &outbox, &folder, 2_000).unwrap();
        let path = folder.join(newer.write.last().unwrap());
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        // And one of a newer app, from another phone: told, not used.
        let keys = Keys::of(&Phrase::parse(&phrase).unwrap().seed(), "regtest");
        let mut future = keys.seal(SNAPSHOT, u64::MAX, [9; 4], b"later").unwrap();
        future[4] = VERSION + 1;
        fs::write(folder.join("s-future.lcb"), future).unwrap();
        let found = find_backup(
            phrase.clone(),
            Network::Regtest,
            folder.display().to_string(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (found.generation, found.newer_unusable, found.writers),
            (older.generation, 2, 2)
        );
        // Of another network, or another wallet: nothing there.
        assert_eq!(
            find_backup(phrase, Network::Signet, folder.display().to_string()).unwrap(),
            None
        );
        let other = wallet(&dir.path().join("other")).backup_phrase().unwrap();
        assert_eq!(
            find_backup(other, Network::Regtest, folder.display().to_string()).unwrap(),
            None
        );
    }

    /// The browser's wallet reads and writes these files with the functions of
    /// `crate::snapshot`: what this wallet writes they unpack, and what they
    /// pack and seal this wallet finds and restores.
    #[test]
    fn the_files_are_those_of_the_shared_snapshot_functions_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let w = wallet(&dir.path().join("w"));
        let phrase = w.backup_phrase().unwrap();
        fs::write(w.dir.join("contacts.json"), b"[]").unwrap();
        let run = publish(&w, &outbox, &folder, 1_000).unwrap();
        let seed = Phrase::parse(&phrase).unwrap().seed();
        let keys = Keys::of(&seed, "regtest");

        // Written here, read by the shared functions: its database whole.
        let written = fs::read(folder.join(run.write.last().unwrap())).unwrap();
        let unpacked = crate::snapshot::unpack(&keys, &written, "regtest", 1 << 30).unwrap();
        assert_eq!(unpacked.manifest.generation, run.generation);
        assert_eq!(unpacked.files["contacts.json"], b"[]");
        assert!(unpacked.files["wallet.sqlite"].starts_with(b"SQLite format 3"));

        // Packed and sealed by them, as the web writes one: found and restored here.
        let files: Vec<(String, Vec<u8>)> = unpacked.files.into_iter().collect();
        let generation = run.generation + 1;
        let plain = pack(&files, "regtest", generation, 2, Vec::new()).unwrap();
        let writer = [4, 3, 2, 1];
        let sealed = keys
            .seal_with(SNAPSHOT, generation, writer, [6; NONCE], &plain)
            .unwrap();
        fs::write(folder.join(snapshot_name(generation, &writer)), sealed).unwrap();
        let found = find_backup(
            phrase.clone(),
            Network::Regtest,
            folder.display().to_string(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (found.generation, found.made_at, found.writers),
            (generation, 2, 2)
        );
        let restored = Wallet::from_backup(
            dir.path().join("restored").display().to_string(),
            phrase.clone(),
            Network::Regtest,
            folder.display().to_string(),
            generation,
            None,
        )
        .unwrap();
        assert_eq!(restored.backup_phrase().unwrap(), phrase);
    }

    #[test]
    fn an_interrupted_run_never_reuses_its_generation_nor_counts_as_published() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let w = wallet(&dir.path().join("w"));
        let BackupStep::Write { run } = w
            .prepare(Target::Folder, (&outbox, &outbox), &[], false, 5_000)
            .unwrap()
        else {
            panic!("a first backup");
        };
        // Copied in part, never published: written again, under a new generation.
        let name = run.write.last().unwrap();
        fs::write(folder.join(name), b"LCAB").unwrap();
        let again = publish(&w, &outbox, &folder, 5_000).unwrap();
        assert!(again.generation > run.generation);
        assert_eq!(again.delete, vec![name.clone()], "its own half a file");
        assert!(
            w.backup_published(again.generation).is_err(),
            "published once"
        );
        // A clock gone back: generations still rise past the folder's.
        fs::write(w.dir.join(Target::Folder.record()), b"not json").unwrap();
        fs::write(w.dir.join("contacts.json"), b"[]").unwrap();
        let back = publish(&w, &outbox, &folder, 1).unwrap();
        assert!(back.generation > again.generation);
        // A new writer, its record lost: deletes nothing it did not write.
        assert!(back.delete.is_empty());
    }

    /// A name planted in the folder, of the most generation a name holds:
    /// read as no snapshot, never overflowing the next generation.
    #[test]
    fn a_planted_name_of_the_most_generation_is_no_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(snapshot_name(u64::MAX, &[9; 4])), b"LCAB").unwrap();
        let w = wallet(&dir.path().join("w"));
        let run = publish(&w, &outbox, &folder, 5_000).unwrap();
        assert_eq!(run.generation, 5_000);
    }

    #[test]
    fn a_folder_that_lost_the_backup_is_written_to_again_one_of_unknown_lengths_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let w = wallet(&dir.path().join("w"));
        licash_contracts::holder::seed_contract(
            &wallet_file(&w.dir),
            "http://hub.example",
            &licash_api::Fees::default(),
        )
        .unwrap();
        let db = Connection::open(wallet_file(&w.dir)).unwrap();
        db.execute("UPDATE contracts SET state = ?1", [vec![5u8; 100_000]])
            .unwrap();
        drop(db);
        let first = publish(&w, &outbox, &folder, 1_000).unwrap();
        // The folder emptied, the wallet unchanged: all written again.
        for name in &first.write {
            fs::remove_file(folder.join(name)).unwrap();
        }
        let again = publish(&w, &outbox, &folder, 2_000).unwrap();
        assert_eq!(again.write.len(), 2);
        // A folder telling no lengths: its blob never rewritten.
        let unknown: Vec<FolderFile> = listing(&folder)
            .into_iter()
            .map(|f| FolderFile { bytes: None, ..f })
            .collect();
        let BackupStep::Write { run } = w
            .prepare(Target::Folder, (&outbox, &outbox), &unknown, true, 3_000)
            .unwrap()
        else {
            panic!("forced");
        };
        assert_eq!(run.write.len(), 1, "the snapshot alone");
        assert!(run.write[0].starts_with("s-"));
    }

    /// Two installs of one wallet back up to one folder: a blob one wrote
    /// is not deleted while a snapshot of the other names it, nor while
    /// one of the other's cannot be read; once none names it, it is.
    #[test]
    fn a_blob_another_install_names_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, folder) = (dir.path().join("outbox"), dir.path().join("folder"));
        fs::create_dir_all(&folder).unwrap();
        let a = wallet(&dir.path().join("a"));
        licash_contracts::holder::seed_contract(
            &wallet_file(&a.dir),
            "http://hub.example",
            &licash_api::Fees::default(),
        )
        .unwrap();
        let state = |w: &Wallet, byte: u8| {
            Connection::open(wallet_file(&w.dir))
                .unwrap()
                .execute("UPDATE contracts SET state = ?1", [vec![byte; 100_000]])
                .unwrap();
        };
        state(&a, 5);
        let first = publish(&a, &outbox, &folder, 1_000).unwrap();
        let blob = first.write[0].clone();
        assert!(blob.starts_with("b-"));
        // Another install, restored from it: naming the same blob.
        let b = Wallet::from_backup(
            dir.path().join("b").display().to_string(),
            a.backup_phrase().unwrap(),
            Network::Regtest,
            folder.display().to_string(),
            first.generation,
            None,
        )
        .unwrap();
        let theirs = publish(&b, &outbox, &folder, 2_000).unwrap();
        assert_eq!(theirs.write.len(), 1, "the snapshot alone");
        // Read once, though no backup is due: not asked for again.
        assert!(publish(&a, &outbox, &folder, 2_500).is_none());
        assert!(a.backup_unread(listing(&folder)).unwrap().is_empty());
        // The first install moves on past it, as far as it keeps.
        state(&a, 6);
        for at in [3_000, 4_000, 5_000] {
            fs::write(a.dir.join("contacts.json"), format!("[{at}]")).unwrap();
            let run = publish(&a, &outbox, &folder, at).unwrap();
            assert!(!run.delete.contains(&blob), "{at}: {:?}", run.delete);
        }
        assert!(folder.join(&blob).exists());
        // The other's snapshot unreadable, as cut short: nothing deleted.
        let snapshot = folder.join(theirs.write.last().unwrap());
        let whole = fs::read(&snapshot).unwrap();
        let (cut, _) = whole.split_at(whole.len() - 1);
        let mut record = Record::load(&a.dir, Target::Folder).unwrap();
        record.others.clear();
        record.save(&a.dir, Target::Folder).unwrap();
        fs::write(&snapshot, cut).unwrap();
        fs::write(a.dir.join("contacts.json"), b"[6000]").unwrap();
        let run = publish(&a, &outbox, &folder, 6_000).unwrap();
        assert!(!run.delete.contains(&blob));
        // Gone: the blob none names now is deleted.
        fs::remove_file(&snapshot).unwrap();
        fs::write(a.dir.join("contacts.json"), b"[7000]").unwrap();
        let run = publish(&a, &outbox, &folder, 7_000).unwrap();
        assert!(run.delete.contains(&blob), "{:?}", run.delete);
    }

    /// The system target as the app keeps it: its own directory, holding
    /// this install's files alone.
    fn publish_system(w: &Wallet, outbox: &Path, system: &Path, at: u64) -> Option<BackupRun> {
        let present = listing(system);
        let BackupStep::Write { run } = w
            .prepare(Target::System, (outbox, outbox), &present, false, at)
            .unwrap()
        else {
            return None;
        };
        for name in &run.write {
            fs::copy(outbox.join(name), system.join(name)).unwrap();
        }
        for name in &run.delete {
            fs::remove_file(system.join(name)).unwrap();
        }
        w.system_backup_published(run.generation).unwrap();
        Some(run)
    }

    #[test]
    fn the_folder_and_the_system_backup_keep_records_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = dir.path().join("outbox");
        let (folder, system) = (dir.path().join("folder"), dir.path().join("system"));
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&system).unwrap();
        let w = wallet(&dir.path().join("w"));

        // The system backup published: the folder's is still due.
        let at = 1_800_000_000_000;
        let first = publish_system(&w, &outbox, &system, at).unwrap();
        assert!(publish_system(&w, &outbox, &system, at + 1).is_none());
        assert!(w.dir.join("autobackup-system.json").is_file());
        assert!(!w.dir.join("autobackup.json").exists());
        let folder_first = publish(&w, &outbox, &folder, at + 2).unwrap();
        assert_eq!(folder_first.generation, at + 2);
        assert!(w.dir.join("autobackup.json").is_file());
        // Each writes under a writer of its own, and the folder's files are
        // none of the system's.
        let writer = |run: &BackupRun| {
            parse_snapshot(run.write.last().unwrap())
                .unwrap()
                .1
                .to_owned()
        };
        assert_ne!(writer(&first), writer(&folder_first));
        assert_eq!(names(&system).len(), 1);
        assert_eq!(names(&folder).len(), 1);

        // A change is due in both; the folder's publishing leaves the
        // system's pending until it is published.
        fs::write(w.dir.join("contacts.json"), b"[]").unwrap();
        assert!(publish(&w, &outbox, &folder, at + 3).is_some());
        assert!(publish(&w, &outbox, &folder, at + 4).is_none());
        let system_second = publish_system(&w, &outbox, &system, at + 5).unwrap();
        assert_eq!(system_second.generation, at + 5);
        assert!(publish_system(&w, &outbox, &system, at + 6).is_none());
        assert_eq!(names(&folder).len(), 2);
        assert_eq!(names(&system).len(), 2);

        // A generation the system's run began is not the folder's.
        fs::write(w.dir.join("contacts.json"), b"[ ]").unwrap();
        let BackupStep::Write { run } = w
            .prepare(
                Target::System,
                (&outbox, &outbox),
                &listing(&system),
                false,
                at + 7,
            )
            .unwrap()
        else {
            panic!("a change is a backup");
        };
        assert!(w.backup_published(run.generation).is_err());
        w.system_backup_published(run.generation).unwrap();
    }

    #[test]
    fn the_system_backup_holds_this_installs_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, system) = (dir.path().join("outbox"), dir.path().join("system"));
        fs::create_dir_all(&system).unwrap();
        let a = wallet(&dir.path().join("a"));
        licash_contracts::holder::seed_contract(
            &wallet_file(&a.dir),
            "http://hub.example",
            &licash_api::Fees::default(),
        )
        .unwrap();
        Connection::open(wallet_file(&a.dir))
            .unwrap()
            .execute("UPDATE contracts SET state = ?1", [vec![5u8; 100_000]])
            .unwrap();
        let first = publish_system(&a, &outbox, &system, 1_000).unwrap();
        let phrase = a.backup_phrase().unwrap();

        // Restored from it, a new install finds the old snapshot there: its
        // first run deletes it, keeps the blob it names too, and writes its own.
        let b = Wallet::from_backup(
            dir.path().join("b").display().to_string(),
            phrase,
            Network::Regtest,
            system.display().to_string(),
            first.generation,
            None,
        )
        .unwrap();
        let second = publish_system(&b, &outbox, &system, 2_000).unwrap();
        assert_eq!(second.delete, vec![first.write[1].clone()]);
        assert!(system.join(&first.write[0]).is_file());
        assert!(system.join(second.write.last().unwrap()).is_file());
        assert!(!system.join(&first.write[1]).exists());
    }

    #[test]
    fn a_wallet_busy_contracting_is_backed_up_later() {
        let dir = tempfile::tempdir().unwrap();
        let w = wallet(&dir.path().join("w"));
        let _held = w.contracting.lock().unwrap();
        let outbox = dir.path().join("outbox").display().to_string();
        assert_eq!(
            w.prepare_backup(outbox.clone(), vec![], false, outbox)
                .unwrap(),
            BackupStep::Busy
        );
    }

    #[test]
    fn names_and_headers() {
        let w = [1, 2, 3, 4];
        assert_eq!(
            parse_snapshot(&snapshot_name(42, &w)),
            Some((42, "01020304"))
        );
        assert_eq!(parse_snapshot("s-42-0102.lcb"), None);
        assert_eq!(
            parse_snapshot(&snapshot_name(MOST_GENERATION, &w)),
            Some((MOST_GENERATION, "01020304"))
        );
        assert_eq!(parse_snapshot(&snapshot_name(u64::MAX, &w)), None);
        assert_eq!(parse_snapshot("b-00.lcb"), None);
        let keys = Keys::of(&[7; 32], "regtest");
        let sealed = keys.seal(SNAPSHOT, 9, w, b"hello").unwrap();
        assert_eq!(sealed.len() as u64, sealed_len(5));
        let opened = keys.open(&sealed).unwrap();
        assert_eq!(
            (opened.kind, opened.generation, opened.plain.as_slice()),
            (SNAPSHOT, 9, &b"hello"[..])
        );
        // A header changed is refused: no renaming a snapshot's generation.
        let mut moved = sealed.clone();
        moved[21] ^= 1;
        assert!(keys.open(&moved).is_err());
        assert!(Keys::of(&[7; 32], "signet").open(&sealed).is_err());
    }

    #[test]
    fn a_file_larger_than_the_app_copies_is_none_of_a_backups() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.lcb");
        let most = backup_file_most();
        // Sparse: no 64 MiB written.
        fs::File::create(&file).unwrap().set_len(most).unwrap();
        assert_eq!(read_most(&file).unwrap().len() as u64, most);
        fs::File::create(&file).unwrap().set_len(most + 1).unwrap();
        let e = read_most(&file).unwrap_err().to_string();
        assert!(e.contains("too large"), "{e}");
    }

    /// The snapshot `tar` made, gzipped and sealed, as the phone reads one.
    fn unpacked_from(tar: &[u8]) -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let name = snapshot_name(archives::GENERATION, &[1, 2, 3, 4]);
        fs::write(dir.path().join(&name), archives::sealed_tar(tar)).unwrap();
        let staged = dir.path().join("staged");
        fs::create_dir(&staged).unwrap();
        unpacked(
            &archives::keys(),
            dir.path(),
            &name,
            Network::Regtest,
            &staged,
        )
        .map(|_| ())
    }

    #[test]
    fn the_disk_reader_on_the_shared_archives_of_a_snapshot() {
        const LINK: &str = "bundle contains a link or non-file entry";
        const UNSAFE: &str = "unsafe or unsupported state path";
        const MANIFEST: &str = "invalid bundle manifest";
        const LISTED: &str = "a snapshot's files are not as it lists them";
        const NEWER: &str = "a backup of a newer version of the app";
        const DISAGREE: &str = "a snapshot whose header and contents disagree";
        const MISSING: &str = "not a Licash state bundle";
        const TRUNCATED: &str = "truncated state file";
        const EOF_OBJECT: &str = "EOF while parsing an object at line 1 column 1";
        const EOF_VALUE: &str = "EOF while parsing a value at line 1 column 3";
        const UNKNOWN: &str = "unknown field `extra`, expected one of `kind`, `format`, \
            `network`, `generation`, `made_at`, `files`, `detached` at line 1 column 22";
        archives::pin(
            "autobackup::unpacked",
            &archives::cases(archives::Flavor::Snapshot),
            &[
                ("database only, manifest last", None),
                ("database only, manifest first", None),
                ("every optional file", None),
                ("legacy contract file", None),
                ("manifest missing", Some(MISSING)),
                ("manifest twice", Some(MANIFEST)),
                ("manifest malformed", Some(EOF_OBJECT)),
                ("manifest with an unknown field", Some(UNKNOWN)),
                ("manifest of exactly 4 MiB", None),
                ("manifest one byte over 4 MiB", Some(MANIFEST)),
                ("symlink", Some(LINK)),
                ("directory", Some(LINK)),
                ("path with ..", Some(UNSAFE)),
                ("absolute path", Some(UNSAFE)),
                ("path of no wallet file", Some(UNSAFE)),
                ("duplicate name", Some("duplicate state file")),
                ("truncated payload", Some(TRUNCATED)),
                ("no database", Some(LISTED)),
                ("file unlisted", Some(LISTED)),
                ("listed file missing", Some(LISTED)),
                ("wrong length", Some(LISTED)),
                ("wrong digest", Some(LISTED)),
                ("invalid app.json", Some(EOF_OBJECT)),
                ("invalid contacts.json", Some(EOF_VALUE)),
                ("both JSON files invalid", Some(EOF_OBJECT)),
                ("invalid app.json, manifest missing", Some(MISSING)),
                ("invalid app.json, manifest malformed", Some(EOF_OBJECT)),
                ("invalid app.json, wrong kind", Some(EOF_OBJECT)),
                ("invalid app.json, wrong digest", Some(EOF_OBJECT)),
                ("wrong kind", Some(NEWER)),
                ("wrong format", Some(NEWER)),
                ("wrong kind, no database", Some(NEWER)),
                ("wrong network", Some(DISAGREE)),
                ("wrong generation", Some(DISAGREE)),
                ("wrong format and network", Some(NEWER)),
                ("wrong network and digest", Some(DISAGREE)),
                (
                    "contract file declared 128 MiB, short body",
                    Some(TRUNCATED),
                ),
                (
                    "contract file declared 128 MiB and a byte, short body",
                    Some("contract state file is too large"),
                ),
                (
                    "contracts-change declared 128 MiB and a byte, short body",
                    Some(TRUNCATED),
                ),
            ],
            |case| unpacked_from(&case.tar),
        );
    }

    #[test]
    fn the_disk_reader_of_a_snapshot_counts_files_before_it_looks_at_the_manifest() {
        use archives::{counted, Flavor};
        let read = |tar: Vec<u8>| unpacked_from(&tar).err().map(|e| e.to_string());
        let listed = Some("a snapshot's files are not as it lists them".to_owned());
        let too_large = Some("state bundle is too large".to_owned());
        assert_eq!(read(counted(Flavor::Snapshot, MAX_FILES, true)), listed);
        assert_eq!(
            read(counted(Flavor::Snapshot, MAX_FILES + 1, true)),
            too_large
        );
        assert_eq!(read(counted(Flavor::Snapshot, MAX_FILES, false)), too_large);
    }
}
