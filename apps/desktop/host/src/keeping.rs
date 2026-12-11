//! What the host keeps in its directory, as the Android app's Settings
//! treat it: how much of it there is (`storage`), its log to read and
//! save (`logs`, `export_logs`), Tor started afresh (`reset_tor`) and the
//! wallet deleted (`delete_wallet`), and a wallet of a build before value
//! notes made one of this build's, its coins kept (`give_up_notes`).
//!
//! Deleting is the one irreversible thing the view can ask. It removes
//! the wallet's own files and nothing else: [`KEPT`] stays, and the
//! directory is checked first ([`deletable`]).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use licash_mobile::{upgrade_summary, wallet_exists};
use serde::Serialize;

use crate::{
    backups::Staged, failure, invalid, lock, read_settings, unavailable, Failure, Host, Open, State,
};

/// What stays in the directory when the wallet is deleted: the lock this
/// host holds, Tor's state and the log. Android keeps its own the same way:
/// the wallet's directory is deleted, not the app's.
const KEPT: [&str; 3] = ["desktop.lock", "tor", "logs"];

/// The wallet's file whose presence says a wallet is here
/// ([`wallet_exists`]): deleted first, so that a deletion that stops partway
/// leaves no wallet that opens, and one that cannot start leaves it whole.
const MARKER: &str = "wallet.sqlite";

/// How long a deletion or a Tor reset waits for the threads still using the
/// wallet (the mailbox waits up to 20 s for a push) before it goes on.
const WAIT: Duration = Duration::from_secs(30);

/// The bytes the host keeps, by what keeps them (Android's Storage).
#[derive(Debug, Serialize)]
pub struct Storage {
    pub total: u64,
    pub wallet: u64,
    pub tor: u64,
    pub logs: u64,
}

/// The bytes of the regular files under `path`, links not followed.
fn size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries.flatten().map(|e| size(&e.path())).sum()
}

/// `dir`, as the one directory a deletion may empty: a real directory
/// (not a link, nor reached by one), with the lock a host makes in the
/// wallet's directory and no other, and neither the file system's root nor
/// the user's home.
fn deletable(dir: &Path) -> Result<PathBuf, Failure> {
    let refuse = |why: &str| invalid(format!("not deleting {}: {why}", dir.display()));
    let meta = std::fs::symlink_metadata(dir).map_err(|e| refuse(&e.to_string()))?;
    if !meta.is_dir() {
        return Err(refuse("it is a link, or not a directory"));
    }
    let real = dir.canonicalize().map_err(|e| refuse(&e.to_string()))?;
    if real.parent().is_none() {
        return Err(refuse("it is the root"));
    }
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .filter_map(|home| Path::new(&home).canonicalize().ok());
    if home.into_iter().any(|home| home == real) {
        return Err(refuse("it is the home directory"));
    }
    let lock = std::fs::symlink_metadata(real.join("desktop.lock"));
    if !lock.is_ok_and(|m| m.is_file()) {
        return Err(refuse("it is not a Licash wallet's directory"));
    }
    Ok(real)
}

/// Remove what is at `path`, a link itself, never what it points to.
fn remove(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// The wallet in `real` (as [`deletable`] made it) deleted: the marker
/// first, then each other entry but [`KEPT`]. A failure of the marker stops
/// before anything else is touched; the others are tried all and named.
fn delete_files(real: &Path) -> Result<(), (bool, String)> {
    let marker = real.join(MARKER);
    if marker.exists() {
        remove(&marker).map_err(|e| (false, format!("{}: {e}", marker.display())))?;
    }
    let mut left = Vec::new();
    let entries = std::fs::read_dir(real).map_err(|e| (true, e.to_string()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let path = real.join(&name);
        // Only what is directly in the directory, by the name it has there.
        if KEPT.iter().any(|kept| name == *kept) || entry.path() != path {
            continue;
        }
        if let Err(e) = remove(&path) {
            left.push(format!("{}: {e}", name.to_string_lossy()));
        }
    }
    match left.is_empty() {
        true => Ok(()),
        false => Err((true, format!("these remain: {}", left.join("; ")))),
    }
}

/// Wait until nothing else holds `open` (the rounds and the mailbox take it
/// for their steps), up to [`WAIT`]: whether it was let go.
fn released(open: &Arc<Open>) -> bool {
    let started = Instant::now();
    while Arc::strong_count(open) > 1 {
        if started.elapsed() > WAIT {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

impl Host {
    /// How much each part of the directory takes.
    pub(crate) fn storage(&self) -> Storage {
        let (mut wallet, mut tor, mut logs) = (0, 0, 0);
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let bytes = size(&entry.path());
                match entry.file_name().to_str() {
                    Some("tor") => tor += bytes,
                    Some("logs") => logs += bytes,
                    _ => wallet += bytes,
                }
            }
        }
        Storage {
            total: wallet + tor + logs,
            wallet,
            tor,
            logs,
        }
    }

    /// The newest lines of the log.
    pub(crate) fn recent_logs(&self) -> Vec<String> {
        self.log.recent()
    }

    /// The log as one file to save, headed by what helps reading it, as the
    /// Android app's. It holds what [`crate::log`] lets through.
    pub(crate) fn export_logs(&self) -> Staged {
        let State {
            network,
            chain,
            tor,
            scan,
            problem,
            ..
        } = self.state();
        let network = serde_json::to_value(network).unwrap_or_default();
        let mut text = format!(
            "Licash {} on {} ({})\n{}: {}, looked in to {}, tor {}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            network.as_str().unwrap_or("no network"),
            chain.as_deref().unwrap_or("no chain source"),
            scan.map_or("none".to_owned(), |s| s.next.to_string()),
            if tor { "on" } else { "off" },
        );
        if let Some(problem) = problem {
            text += &format!("problem: {}\n", crate::log::redact(&problem));
        }
        let mut saved = self.log.saved();
        if saved.is_empty() {
            saved = self.log.recent().join("\n");
        }
        text += &format!("\n== app.log\n{saved}\n");
        Staged {
            name: "licash-logs.txt".into(),
            base64: STANDARD.encode(text),
        }
    }

    /// The wallet deleted, after `confirm` says `delete`: closed first, its
    /// files removed ([`delete_files`]), the host as before a wallet was
    /// made. The log and Tor's state stay.
    pub(crate) fn delete_wallet(&self, confirm: &str) -> Result<(), Failure> {
        if confirm != "delete" {
            return Err(invalid("type delete to confirm"));
        }
        let _held = self.hold();
        let real = deletable(&self.dir)?;
        let open = lock(&self.open).take();
        if open.is_none() && !wallet_exists(real.display().to_string()) {
            return Err(invalid("there is no wallet to delete"));
        }
        if let Some(open) = open {
            released(&open);
        }
        let deleted = delete_files(&real);
        if let Err((false, why)) = &deleted {
            // Nothing was removed: the wallet is as it was, opened again.
            if let Err(e) = self.reopen() {
                let message = e["message"].as_str().unwrap_or_default().to_owned();
                self.update(|state| state.problem = Some(message));
            }
            return Err(invalid(why));
        }
        tracing::info!("wallet deleted");
        *lock(&self.learned) = None;
        *lock(&self.health) = Default::default();
        *lock(&self.background) = Default::default();
        self.update(|state| {
            *state = State {
                revision: state.revision + 1,
                ..State::default()
            };
        });
        deleted.map_err(|(_, why)| invalid(format!("the wallet is deleted, but {why}")))
    }

    /// The notes of a wallet of a build before value notes given up, as its
    /// owner asked: its coins on Bitcoin kept, the wallet as it was set aside
    /// in the directory returned, and the wallet opened. Refused if a wallet
    /// is open, or the file is not one of that build.
    pub(crate) fn give_up_notes(&self) -> Result<String, Failure> {
        let _held = self.hold();
        if lock(&self.open).is_some() {
            return Err(invalid("the wallet is open: there are no notes to give up"));
        }
        let dir = self.dir.display().to_string();
        if upgrade_summary(dir.clone()).map_err(failure)?.is_none() {
            return Err(invalid("the wallet is of this build already"));
        }
        let aside = licash_mobile::give_up_notes(dir).map_err(failure)?;
        tracing::info!(aside, "notes given up, the coins kept");
        self.update(|state| state.upgrade = None);
        if let Err(e) = self.reopen() {
            let message = e["message"].as_str().unwrap_or_default().to_owned();
            self.update(|state| state.problem = Some(message));
            return Err(e);
        }
        Ok(aside)
    }

    /// Tor started afresh: what it learned of the Tor network (its state
    /// and directory cache) forgotten, the wallet opened again through a new
    /// client. Nothing the wallet holds is touched.
    pub(crate) fn reset_tor(&self) -> Result<(), Failure> {
        let _held = self.hold();
        if !read_settings(&self.dir)?.tor {
            return Err(invalid("Tor is off"));
        }
        let open = lock(&self.open)
            .take()
            .ok_or_else(|| invalid("there is no wallet yet"))?;
        let busy = |open: Arc<Open>| {
            *lock(&self.open) = Some(open);
            unavailable("Tor is in use: try again in a moment")
        };
        if !released(&open) {
            return Err(busy(open));
        }
        drop(open);
        // The wallet is gone, so what is left of the client is the host's.
        let client = lock(&self.tor).take();
        if let Some(client) = client {
            if Arc::strong_count(&client) > 1 {
                *lock(&self.tor) = Some(client);
                return self.reopen_after("Tor is in use: try again in a moment");
            }
        }
        let tor_dir = self.dir.join("tor");
        for part in ["state", "cache"] {
            let path = tor_dir.join(part);
            match remove(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    let why = format!("{}: {e}", path.display());
                    return self.reopen_after(&why);
                }
            }
        }
        tracing::info!("Tor's state forgotten");
        self.reopen()
    }

    /// The wallet opened again after a reset that stopped, and its reason.
    fn reopen_after(&self, why: &str) -> Result<(), Failure> {
        self.reopen()?;
        Err(unavailable(why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A directory as the host leaves a wallet's: the files of a wallet, a
    /// lock, Tor's state and a log.
    fn wallet_dir(dir: &Path) {
        for file in [
            "desktop.lock",
            "wallet.sqlite",
            "wallet.sqlite-wal",
            "app.json",
            "desktop.json",
            "tor/state/a",
            "tor/cache/b",
            "logs/app.log",
            "exports/old.bundle",
        ] {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
    }

    #[test]
    fn a_deletion_removes_the_wallets_files_and_nothing_outside() {
        let outer = tempfile::tempdir().unwrap();
        let dir = outer.path().join("data");
        wallet_dir(&dir);
        fs::write(outer.path().join("neighbor.txt"), "keep").unwrap();
        let elsewhere = outer.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("precious"), "keep").unwrap();
        // A link inside the directory is removed, its target is not.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, dir.join("exports/link")).unwrap();

        let real = deletable(&dir).unwrap();
        delete_files(&real).unwrap();

        let mut left: Vec<String> = walk(&dir);
        left.sort();
        assert_eq!(
            left,
            [
                "desktop.lock",
                "logs",
                "logs/app.log",
                "tor",
                "tor/cache",
                "tor/cache/b",
                "tor/state",
                "tor/state/a"
            ]
        );
        assert!(!wallet_exists(dir.display().to_string()));
        assert_eq!(
            fs::read(outer.path().join("neighbor.txt")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read(elsewhere.join("precious")).unwrap(), b"keep");
    }

    fn walk(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_owned()];
        while let Some(at) = todo.pop() {
            for entry in fs::read_dir(at).unwrap().flatten() {
                let path = entry.path();
                out.push(path.strip_prefix(dir).unwrap().display().to_string());
                if entry.file_type().unwrap().is_dir() {
                    todo.push(path);
                }
            }
        }
        out
    }

    #[test]
    fn a_directory_that_is_not_a_wallets_is_refused() {
        let outer = tempfile::tempdir().unwrap();
        // No lock: not made by a host.
        let plain = outer.path().join("documents");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("thesis.txt"), "mine").unwrap();
        assert!(deletable(&plain).is_err());
        assert!(deletable(&outer.path().join("missing")).is_err());
        assert!(deletable(Path::new("/")).is_err());
        // A link to a wallet's directory is not followed.
        #[cfg(unix)]
        {
            let real = outer.path().join("data");
            wallet_dir(&real);
            let link = outer.path().join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(deletable(&link).is_err());
            assert!(deletable(&real).is_ok());
        }
        assert_eq!(fs::read(plain.join("thesis.txt")).unwrap(), b"mine");
    }

    #[test]
    fn storage_counts_each_part_apart() {
        let dir = tempfile::tempdir().unwrap();
        wallet_dir(dir.path());
        fs::write(dir.path().join("tor/state/a"), "12345").unwrap();
        fs::write(dir.path().join("exports/old.bundle"), "12345").unwrap();
        let host = Host::new(dir.path(), |_: &State| {}).unwrap();
        let storage = host.storage();
        assert_eq!(storage.tor, 5 + 1);
        assert_eq!(storage.logs, 1);
        assert_eq!(storage.total, storage.wallet + storage.tor + storage.logs);
        assert!(storage.wallet >= 5, "{storage:?}");
    }
}
