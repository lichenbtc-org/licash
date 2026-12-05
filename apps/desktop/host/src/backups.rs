//! Backups and the state bundle, as the view asks for them. The view never
//! names a path: files go in and out as base64 in the calls' arguments and
//! answers, staged here in directories of the wallet's own, emptied after.
//!
//! A wallet restored is made in a directory of its own first, its network
//! checked, then its files moved into the host's.

use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use licash_mobile::{backup_file_most, find_backup, LicashError, Network, Wallet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{read, Host};

/// A file of a backup, with its name in the backup's folder.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Staged {
    pub name: String,
    /// The file's bytes, base64.
    pub base64: String,
}

/// What `prepare_backup` answers: the step, and the files it says to write.
#[derive(Debug, Serialize)]
pub struct Prepared {
    pub step: Value,
    /// Those of `step`'s `write`, by name, ready to copy to the folder.
    pub files: Vec<Staged>,
}

/// What `export_state_bundle` answers: the bundle, base64.
#[derive(Debug, Serialize)]
pub struct Bundle {
    pub name: String,
    pub base64: String,
}

fn failed(reason: impl ToString) -> LicashError {
    LicashError::Failed {
        reason: reason.to_string(),
    }
}

fn invalid(reason: impl ToString) -> LicashError {
    LicashError::Invalid {
        reason: reason.to_string(),
    }
}

/// A file name that stays in its directory.
fn plain(name: &str) -> Result<&str, LicashError> {
    let ok = !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(name)
    } else {
        Err(invalid(format!("not a name of a backup's file: {name:?}")))
    }
}

/// An empty directory `dir/name`, made again.
fn fresh(dir: &Path, name: &str) -> Result<PathBuf, LicashError> {
    let path = dir.join(name);
    match std::fs::remove_dir_all(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(failed(format!("{}: {e}", path.display()))),
    }
    std::fs::create_dir_all(&path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
    Ok(path)
}

/// Removes its directory when it goes: the staged files are a copy of the
/// backup's, never kept.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Host {
    /// A backup made, its files to write read back: `present` is what the
    /// folder holds ([`licash_mobile`]'s `FolderFile`s), `others` copies of
    /// the other installs' files of it that `backup_unread` named.
    pub(crate) fn prepare_backup(
        &self,
        w: &Wallet,
        present: Value,
        force: bool,
        others: Vec<Staged>,
    ) -> Result<Prepared, LicashError> {
        let outbox = Scratch(fresh(&self.dir, "backup-outbox")?);
        let copies = Scratch(fresh(&self.dir, "backup-others")?);
        stage(&copies.0, &others)?;
        let step = w.prepare_backup(
            outbox.0.display().to_string(),
            read(present)?,
            force,
            copies.0.display().to_string(),
        )?;
        let step = serde_json::to_value(&step).map_err(failed)?;
        let mut files = Vec::new();
        for name in step["run"]["write"].as_array().into_iter().flatten() {
            let name = name.as_str().unwrap_or_default();
            let bytes = std::fs::read(outbox.0.join(plain(name)?)).map_err(failed)?;
            files.push(Staged {
                name: name.to_owned(),
                base64: STANDARD.encode(bytes),
            });
        }
        Ok(Prepared { step, files })
    }

    /// The wallet's state as one bundle, to restore it elsewhere with
    /// `from_state_bundle`.
    pub(crate) fn export_state_bundle(&self, w: &Wallet) -> Result<Bundle, LicashError> {
        let scratch = Scratch(fresh(&self.dir, "exports")?);
        let name = format!(
            "licash-state-{}.bundle",
            licash_mobile::chain_name(w.network())
        );
        let path = scratch.0.join(&name);
        w.export_state_bundle(path.display().to_string())?;
        let bytes = std::fs::read(&path).map_err(failed)?;
        Ok(Bundle {
            name,
            base64: STANDARD.encode(bytes),
        })
    }

    /// The wallet of a bundle installed in the host's directory, its
    /// network said before it is kept: only a test network's is.
    pub(crate) fn install_bundle(&self, bundle: &str) -> Result<(), NotInstalled> {
        let bytes = STANDARD.decode(bundle).map_err(invalid)?;
        let staging = Scratch(fresh(&self.dir, "restoring")?);
        let file = staging.0.join("state.bundle");
        std::fs::write(&file, bytes).map_err(failed)?;
        let target = staging.0.join("wallet");
        let restored = Wallet::from_state_bundle(
            target.display().to_string(),
            file.display().to_string(),
            None,
        )?;
        let network = restored.network();
        drop(restored);
        crate::testing_only(network).map_err(|_| {
            invalid("this bundle is of a Bitcoin wallet: this build of Licash is for test networks")
        })?;
        self.move_in(staging, &target)
    }

    /// The newest backup `files` hold of the wallet of `phrase` on
    /// `network`, if one restores whole.
    pub(crate) fn find_backup(
        &self,
        phrase: String,
        network: Network,
        files: Vec<Staged>,
    ) -> Result<Option<Value>, LicashError> {
        crate::testing_only(network).map_err(|_| refused_network())?;
        let copies = Scratch(fresh(&self.dir, "restoring-files")?);
        stage(&copies.0, &files)?;
        find_backup(phrase, network, copies.0.display().to_string())?
            .map(|found| serde_json::to_value(found).map_err(failed))
            .transpose()
    }

    /// The wallet of the backup of `generation` in `files` installed in
    /// the host's directory: a test network's only.
    pub(crate) fn install_backup(
        &self,
        phrase: String,
        network: Network,
        files: Vec<Staged>,
        generation: u64,
    ) -> Result<(), NotInstalled> {
        crate::testing_only(network).map_err(|_| refused_network())?;
        let staging = Scratch(fresh(&self.dir, "restoring")?);
        let copies = staging.0.join("files");
        std::fs::create_dir(&copies).map_err(failed)?;
        stage(&copies, &files)?;
        let target = staging.0.join("wallet");
        let restored = Wallet::from_backup(
            target.display().to_string(),
            phrase,
            network,
            copies.display().to_string(),
            generation,
            None,
        )?;
        drop(restored);
        self.move_in(staging, &target)
    }

    /// The files of `target`, a wallet restored, moved into the host's
    /// directory. If one cannot be, those moved are named, none of them
    /// removed, and what stayed is kept in `target`.
    fn move_in(&self, staging: Scratch, target: &Path) -> Result<(), NotInstalled> {
        let mut moved = Vec::new();
        let mut entries = std::fs::read_dir(target)
            .and_then(|entries| {
                entries
                    .map(|e| e.map(|e| e.file_name()))
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(failed)?;
        // The wallet's own file last: a directory holds a wallet only once
        // all of it is there.
        entries.sort_by_key(|name| (name == "wallet.sqlite", name.clone()));
        for name in entries {
            if let Err(e) = std::fs::rename(target.join(&name), self.dir.join(&name)) {
                let why = format!("{}: {e}", name.to_string_lossy());
                let error = partial(&moved, target, why, &self.dir);
                return Err(keep(staging, error, !moved.is_empty()));
            }
            moved.push(name.to_string_lossy().into_owned());
        }
        Ok(())
    }
}

/// Why a wallet restored was not installed, and whether any of its files
/// reached the host's directory before it failed.
pub(crate) struct NotInstalled {
    pub(crate) error: LicashError,
    pub(crate) partial: bool,
}

impl From<LicashError> for NotInstalled {
    fn from(error: LicashError) -> Self {
        Self {
            error,
            partial: false,
        }
    }
}

/// What the files moved say of a move that failed partway.
fn partial(moved: &[String], target: &Path, why: String, dir: &Path) -> LicashError {
    if moved.is_empty() {
        return failed(format!("the restored wallet could not be moved in: {why}"));
    }
    failed(format!(
        "the restored wallet was moved into {} in part and not finished ({why}). Moved, and \
         kept there: {}. Not moved, kept in {}: nothing was deleted. Do not open this wallet \
         as it stands: move the rest in by hand, or remove those moved and restore again",
        dir.display(),
        moved.join(", "),
        target.display(),
    ))
}

/// `staging` kept, not removed, if files were moved from it: it holds the
/// rest of the wallet.
fn keep(staging: Scratch, error: LicashError, partial: bool) -> NotInstalled {
    if partial {
        std::mem::forget(staging);
    }
    NotInstalled { error, partial }
}

fn refused_network() -> LicashError {
    invalid("this wallet is of Bitcoin: this build of Licash is for test networks")
}

/// `files` written in `dir`, each as large as a backup's file may be.
fn stage(dir: &Path, files: &[Staged]) -> Result<(), LicashError> {
    for file in files {
        let most = usize::try_from(backup_file_most()).unwrap_or(usize::MAX);
        if file.base64.len() / 4 * 3 > most.saturating_add(3) {
            return Err(invalid(format!(
                "{} is larger than a backup's file",
                file.name
            )));
        }
        let bytes = STANDARD.decode(&file.base64).map_err(invalid)?;
        std::fs::write(dir.join(plain(&file.name)?), bytes).map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A move that fails partway names the files moved, deletes none of
    /// them, and keeps what stayed.
    #[test]
    fn a_move_that_fails_partway_says_what_moved() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new(dir.path(), |_: &crate::State| {}).unwrap();
        let staging = Scratch(fresh(dir.path(), "restoring").unwrap());
        let target = staging.0.join("wallet");
        std::fs::create_dir_all(&target).unwrap();
        for name in ["app.json", "wallet.sqlite"] {
            std::fs::write(target.join(name), name).unwrap();
        }
        // The wallet's file cannot be put where a directory is.
        std::fs::create_dir_all(dir.path().join("wallet.sqlite/in")).unwrap();
        let kept = staging.0.clone();
        let Err(NotInstalled { error, partial }) = host.move_in(staging, &target) else {
            panic!("moved over a directory");
        };
        assert!(partial);
        let message = error.to_string();
        assert!(message.contains("app.json"), "{message}");
        assert!(message.contains(&target.display().to_string()), "{message}");
        assert_eq!(
            std::fs::read(dir.path().join("app.json")).unwrap(),
            b"app.json"
        );
        assert!(target.join("wallet.sqlite").exists(), "kept: {kept:?}");
    }
}
