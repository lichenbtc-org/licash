//! Automatic backups to a folder the person chose, as the Android app's
//! (`Engine.autoBackup`, `Backup.kt`): the same files, written by the same
//! core (`licash_mobile`'s `prepare_backup`), into a folder on this
//! computer that a sync tool (Syncthing, Nextcloud) can carry away.
//!
//! What is written, and what is deleted, is the core's to say:
//!
//! - the folder is `Licash-<id>` inside the one chosen, or the chosen one
//!   itself if it is named so;
//! - `s-<generation>-<writer>.lcb` is a snapshot; the newest three of this
//!   install stay, older ones are deleted once a newer is whole;
//! - `b-<name>.lcb` is a large contract state, kept while any snapshot
//!   names it.
//!
//! Each file is written whole under a new temporary name no one can guess
//! (never through a link planted in the folder), synced, then renamed, so a
//! sync tool never sees one in part. A folder that is itself a link, made
//! by the app, is refused.
//!
//! What is kept, in `desktop.json`: the folder's path (`backup_folder`) and
//! when a backup was last written (`backup_at`, in ms). Absent (a wallet
//! of an earlier version, or one whose person never chose a folder) means
//! off: nothing is ever written to a folder not chosen. The folder is
//! recorded before the first backup is written, so one that fails is
//! shown as failing, not forgotten.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use licash_mobile::{backup_file_most, Wallet};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{backups::Staged, invalid, lock, read_settings, write_settings, Failure, Host, Open};

/// How automatic backups stand, as the view shows them (Android's
/// `AutoBackup`): none while no folder is chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FolderBackup {
    /// The folder chosen, as a path.
    pub folder: String,
    /// When a backup was last written, in ms since the epoch.
    pub at: Option<u64>,
    /// Why the last attempt failed, if it did.
    pub problem: Option<String>,
}

/// A change is written once the wallet rests this long, or this long after
/// the first change at the latest.
const REST: Duration = Duration::from_secs(30);
const MOST: Duration = Duration::from_secs(5 * 60);
/// With no change, a look this often (the core writes one only if the last
/// is a day old or gone from the folder).
const LOOK: Duration = Duration::from_secs(60 * 60);
/// After a failure, none is tried again before this.
const RETRY: Duration = Duration::from_secs(5 * 60);
/// Other installs' snapshots copied to read, at most.
const OTHERS_MOST: usize = 16;

/// When changes were seen and backups tried, since the wallet opened: held
/// while a backup is made, so one at a time.
#[derive(Default)]
pub struct Clock {
    /// The wallet's files as last seen, and as they were when last backed up.
    seen: Option<String>,
    backed: Option<String>,
    /// Since when, and when last, the wallet changed with no backup since.
    changed_first: Option<Instant>,
    changed_last: Option<Instant>,
    looked: Option<Instant>,
    retry: Option<Instant>,
}

/// What a backup did.
#[derive(Debug, PartialEq, Eq)]
enum Done {
    Written {
        files: usize,
        deleted: usize,
    },
    Unchanged,
    /// Contract work is under way: the change is still due.
    Busy,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The folder of the backups in `root`: `root` itself if it is named
/// `name`, else the one of that name in it, made if not there. `root` must
/// be there: a folder gone is not made again. `root` may be a link (the
/// person's choice); the folder made in it must not be, as anyone who can
/// add to `root` could point a link of that name anywhere.
fn folder_in(root: &Path, name: &str) -> Result<PathBuf, String> {
    if !root.is_dir() {
        return Err(format!("the backup folder {} is not there", root.display()));
    }
    if root.file_name().is_some_and(|n| n == name) {
        return Ok(root.to_owned());
    }
    let dir = root.join(name);
    match std::fs::create_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            match std::fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_dir() => Ok(dir),
                Ok(m) if m.file_type().is_symlink() => Err(format!(
                    "{} is a link, not a folder: remove it or choose another folder",
                    dir.display()
                )),
                Ok(_) => Err(format!("{} is not a folder", dir.display())),
                Err(e) => Err(format!("{}: {e}", dir.display())),
            }
        }
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// A temporary name in the backup folder that no one can know before it is
/// made: `.<name>.<16 hex>.part`. The hex comes from the std hasher's
/// per-process random keys, mixed with the process, time and a counter; the
/// name is only a first guard, as the file is made with `create_new`, which
/// fails on anything there, a link included.
fn temp_name(name: &str) -> String {
    use std::{
        collections::hash_map::RandomState,
        hash::{BuildHasher, Hasher},
        sync::atomic::{AtomicU64, Ordering},
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!(".{name}.{:016x}.part", h.finish())
}

/// `bytes` written to `dir/name` whole, or not at all, and read back as
/// long as it is. The bytes go to a new file of an unpredictable name
/// (never to one already there, so never through a link planted in the
/// folder), are synced, and renamed over `name` (a rename replaces a link
/// of that name, it does not follow it).
fn write_whole(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let part = dir.join(temp_name(name));
    let path = dir.join(name);
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&part, &path))
        .map_err(|e| format!("{}: {e}", path.display()))
        .and_then(|()| match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() && m.len() == bytes.len() as u64 => Ok(()),
            Ok(m) if m.is_file() => Err(format!(
                "{name} written in part: {} of {} bytes",
                m.len(),
                bytes.len()
            )),
            Ok(_) => Err(format!("{name} is not a file once written")),
            Err(e) => Err(format!("{}: {e}", path.display())),
        });
    if result.is_err() {
        // Does not follow a link: at worst removes the entry itself.
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// The most entries looked at in a folder read to restore from (Android's
/// `MOST_BACKUP_FILES`): a folder with more is not one of backups.
pub const READ_ENTRIES_MOST: usize = 4096;
/// The most bytes of files read from it in all, as they go to the view whole.
pub const READ_BYTES_MOST: u64 = 128 * 1024 * 1024;

/// Whether `name` is a file of a backup: a snapshot or a state kept beside it.
fn is_backup_file(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("s-")
        .or_else(|| name.strip_prefix("b-"))
        .and_then(|rest| rest.strip_suffix(".lcb"))
    else {
        return false;
    };
    !stem.is_empty()
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Whether `name` is a wallet's backup folder, `Licash-<id>`.
fn is_backup_folder(name: &str) -> bool {
    name.strip_prefix("Licash-").is_some_and(|id| {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

/// The backups of the folder `root` a person chose to restore from: the
/// backup files in it, and in its folders named as a wallet's own
/// (`Licash-<id>`, not deeper), each read whole. Nothing else is read: no
/// file of another name, none larger than a backup's file is
/// (`backup_file_most`), none that is a link (a link is followed to nothing,
/// as the folder is the person's and a link in it may point anywhere). More
/// than [`READ_ENTRIES_MOST`] entries, or [`READ_BYTES_MOST`] bytes of
/// files, is no folder of backups: refused.
pub(crate) fn read_folder(root: &Path) -> Result<Vec<Staged>, String> {
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let most = backup_file_most();
    let mut seen = 0usize;
    let mut bytes = 0u64;
    let mut out: Vec<Staged> = Vec::new();
    // The folder's own files first, then those of the wallets' folders in it.
    let mut folders = std::collections::VecDeque::from([(
        root.to_owned(),
        // A wallet's own folder, chosen itself, holds no other.
        !root
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_backup_folder),
    )]);
    while let Some((dir, deeper)) = folders.pop_front() {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            seen += 1;
            if seen > READ_ENTRIES_MOST {
                return Err(format!(
                    "The folder holds more than {READ_ENTRIES_MOST} files: choose the one the backups are in."
                ));
            }
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            if let (Ok(kind), Ok(name)) = (entry.file_type(), entry.file_name().into_string()) {
                entries.push((name, kind, entry.path()));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind, path) in entries {
            if kind.is_dir() {
                if deeper && is_backup_folder(&name) {
                    folders.push_back((path, false));
                }
            } else if kind.is_file() && is_backup_file(&name) && !out.iter().any(|f| f.name == name)
            {
                let len = std::fs::metadata(&path)
                    .map_err(|e| format!("{name}: {e}"))?
                    .len();
                if len > most {
                    continue;
                }
                bytes += len;
                if bytes > READ_BYTES_MOST {
                    return Err(format!(
                        "The backups in the folder are more than {} MB: choose the one the backups are in.",
                        READ_BYTES_MOST / (1024 * 1024)
                    ));
                }
                let content = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
                out.push(Staged {
                    name,
                    base64: STANDARD.encode(content),
                });
            }
        }
    }
    Ok(out)
}

impl Host {
    /// A backup of `w` into `root`, if the wallet changed since the last or
    /// `force`.
    fn write_folder(&self, w: &Wallet, root: &Path, force: bool) -> Result<Done, String> {
        let dir = folder_in(root, &w.backup_folder().map_err(|e| e.to_string())?)?;
        let mut present = Vec::new();
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            // Links are not files here: `DirEntry::metadata` does not follow them.
            let meta = entry.metadata().map_err(|e| e.to_string())?;
            if let (true, Ok(name)) = (meta.file_type().is_file(), entry.file_name().into_string())
            {
                present.push(json!({"name": name, "bytes": meta.len()}));
            }
        }
        // Other installs' snapshots not read yet, copied for their blobs to be kept.
        let most = backup_file_most();
        let mut budget = most;
        let mut others = Vec::new();
        let unread = crate::read(Value::Array(present.clone()))
            .and_then(|present| w.backup_unread(present))
            .map_err(|e| e.to_string())?;
        for name in unread.into_iter().take(OTHERS_MOST) {
            let path = dir.join(&name);
            // A link is not read: it may point anywhere.
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > budget {
                continue;
            }
            match std::fs::read(&path) {
                Ok(bytes) => {
                    budget -= meta.len();
                    others.push(Staged {
                        name,
                        base64: STANDARD.encode(bytes),
                    });
                }
                Err(e) => tracing::warn!("another install's backup {name}: {e}"),
            }
        }
        let prepared = self
            .prepare_backup(w, Value::Array(present), force, others)
            .map_err(|e| e.to_string())?;
        match prepared.step["type"].as_str() {
            Some("busy") => return Ok(Done::Busy),
            Some("write") => {}
            _ => return Ok(Done::Unchanged),
        }
        let run = &prepared.step["run"];
        for file in &prepared.files {
            let bytes = STANDARD.decode(&file.base64).map_err(|e| e.to_string())?;
            write_whole(&dir, &file.name, &bytes)?;
        }
        let mut deleted = 0;
        for name in run["delete"].as_array().into_iter().flatten() {
            let Some(name) = name.as_str() else { continue };
            // Names the core gives are plain; one that is not is not ours to delete.
            if name.contains(['/', '\\']) || name.starts_with('.') {
                continue;
            }
            match std::fs::remove_file(dir.join(name)) {
                Ok(()) => deleted += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!("an old backup's file {name}: {e}"),
            }
        }
        let generation = run["generation"].as_u64().unwrap_or_default();
        w.backup_published(generation).map_err(|e| e.to_string())?;
        tracing::info!(
            "backup written: {} files, {deleted} deleted",
            prepared.files.len()
        );
        Ok(Done::Written {
            files: prepared.files.len(),
            deleted,
        })
    }

    /// A backup made now, under `clock`, into the folder chosen, and said
    /// in the state: written (at what time) or failing (why).
    fn backup_into_chosen(
        &self,
        open: &Open,
        clock: &mut Clock,
        force: bool,
    ) -> Result<(), String> {
        let settings = read_settings(&self.dir).map_err(|e| message(&e))?;
        let Some(folder) = settings.backup_folder.clone() else {
            return Err("no backup folder is chosen".into());
        };
        let w = &open.wallet;
        clock.looked = Some(Instant::now());
        // What this backup holds at least: changes after it are due still.
        let stamp = w.backup_stamp();
        match self.write_folder(w, Path::new(&folder), force) {
            Ok(done) => {
                let mut at = settings.backup_at;
                if matches!(done, Done::Written { .. }) {
                    at = Some(now_ms());
                    let mut kept = read_settings(&self.dir).map_err(|e| message(&e))?;
                    kept.backup_at = at;
                    write_settings(&self.dir, &kept).map_err(|e| message(&e))?;
                }
                if done != Done::Busy {
                    clock.backed = Some(stamp);
                    clock.retry = None;
                    self.update(|state| {
                        state.backup = Some(FolderBackup {
                            folder,
                            at,
                            problem: None,
                        });
                    });
                }
                Ok(())
            }
            Err(why) => {
                tracing::warn!("an automatic backup: {why}");
                // Tried again in a while, not every round.
                clock.retry = Some(Instant::now() + RETRY);
                self.update(|state| {
                    state.backup = Some(FolderBackup {
                        folder,
                        at: settings.backup_at,
                        problem: Some(why.clone()),
                    });
                });
                Err(why)
            }
        }
    }

    /// Automatic backups to the folder at `path`, chosen by the person: kept
    /// first, then the first backup written now. The folder stays chosen if
    /// that fails, and is shown failing.
    pub(crate) fn start_backups(&self, path: &str) -> Result<(), Failure> {
        let open = self
            .current()
            .ok_or_else(|| invalid("there is no wallet yet"))?;
        if !Path::new(path).is_absolute() || !Path::new(path).is_dir() {
            return Err(invalid(format!("{path} is not a folder")));
        }
        {
            let _held = self.hold();
            let mut settings = read_settings(&self.dir)?;
            settings.backup_folder = Some(path.to_owned());
            settings.backup_at = None;
            write_settings(&self.dir, &settings)?;
        }
        self.update(|state| {
            state.backup = Some(FolderBackup {
                folder: path.to_owned(),
                at: None,
                problem: None,
            });
        });
        tracing::info!("automatic backups on");
        let mut clock = lock(&self.backup_clock);
        *clock = Clock::default();
        self.backup_into_chosen(&open, &mut clock, true)
            .map_err(invalid)
    }

    /// A backup written now, changed or not.
    pub(crate) fn backup_again(&self) -> Result<(), Failure> {
        let open = self
            .current()
            .ok_or_else(|| invalid("there is no wallet yet"))?;
        let mut clock = lock(&self.backup_clock);
        self.backup_into_chosen(&open, &mut clock, true)
            .map_err(invalid)
    }

    /// No more automatic backups: those in the folder stay.
    pub(crate) fn stop_backups(&self) -> Result<(), Failure> {
        let _held = self.hold();
        let mut settings = read_settings(&self.dir)?;
        settings.backup_folder = None;
        settings.backup_at = None;
        write_settings(&self.dir, &settings)?;
        *lock(&self.backup_clock) = Clock::default();
        self.update(|state| state.backup = None);
        tracing::info!("automatic backups off");
        Ok(())
    }

    /// A round's look at whether a backup is due, if a folder is chosen:
    /// the wallet changed, once it rested 30 seconds, or 5 minutes after a
    /// change at the latest; else hourly, which writes one only if the last
    /// is a day old or gone from the folder.
    pub(crate) fn auto_backup(&self, open: &Open) {
        let Some(_) = read_settings(&self.dir).ok().and_then(|s| s.backup_folder) else {
            return;
        };
        // One at a time: another under way sees this change too.
        let Ok(mut clock) = self.backup_clock.try_lock() else {
            return;
        };
        let now = Instant::now();
        let stamp = open.wallet.backup_stamp();
        if clock.seen.as_ref() != Some(&stamp) {
            if clock.seen == clock.backed {
                clock.changed_first = Some(now);
            }
            clock.seen = Some(stamp.clone());
            clock.changed_last = Some(now);
        }
        let since = |at: Option<Instant>| at.map(|at| now.duration_since(at));
        let due = if clock.retry.is_some_and(|at| now < at) {
            false
        } else if clock.backed.as_ref() != Some(&stamp) {
            since(clock.changed_last).is_some_and(|d| d >= REST)
                || since(clock.changed_first).is_some_and(|d| d >= MOST)
        } else {
            since(clock.looked).is_none_or(|d| d >= LOOK)
        };
        if due {
            let _ = self.backup_into_chosen(open, &mut clock, false);
        }
    }
}

/// What a failure says, in a line.
fn message(failure: &Failure) -> String {
    failure["message"]
        .as_str()
        .map_or_else(|| failure.to_string(), str::to_owned)
}

/// The backup the settings say is on, for the state when a wallet opens.
pub(crate) fn chosen(settings: &crate::Settings) -> Option<FolderBackup> {
    settings.backup_folder.clone().map(|folder| FolderBackup {
        folder,
        at: settings.backup_at,
        problem: None,
    })
}
