//! The desktop app's log, as the Android app's `AppLog` keeps it: the
//! newest lines in memory for the Settings page, and a file under the
//! wallet's directory (`logs/app.log`), moved aside to `app.log.1` once it
//! passes [`FILE_MAX`] bytes, so the log never takes more than twice that.
//!
//! What reaches it is the `tracing` output of the app, the wallet core's
//! and the host's. None of it is a secret by what those log (ids, hubs'
//! addresses, amounts, errors); as a second line of defense each line is
//! made safe first ([`redact`]): credentials in a URL, extended private
//! keys, Nostr secret keys, and the value of anything named like a seed,
//! a password or a preimage are cut out.

use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// The most bytes `app.log` grows to before it is moved aside.
pub const FILE_MAX: u64 = 1 << 20;

/// How many of the newest lines are kept in memory.
const KEEP: usize = 300;

/// What a line shows in place of what was cut out.
const CUT: &str = "[redacted]";

/// The log: in memory, and in a file if one was named.
pub struct Log {
    inner: Mutex<Inner>,
}

struct Inner {
    recent: VecDeque<String>,
    /// `<wallet dir>/logs/app.log`, if kept in a file.
    path: Option<PathBuf>,
    file: Option<File>,
    size: u64,
}

impl Log {
    /// A log kept in memory and in `dir/logs/app.log`, the file made when
    /// the first line is written.
    pub fn in_dir(dir: &Path) -> Self {
        Self::new(Some(dir.join("logs").join("app.log")))
    }

    fn new(path: Option<PathBuf>) -> Self {
        Self {
            inner: Mutex::new(Inner {
                recent: VecDeque::new(),
                path,
                file: None,
                size: 0,
            }),
        }
    }

    /// The lines of `text` (what one event wrote), made safe, kept.
    pub fn record(&self, text: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for line in text.lines() {
            let line = redact(&without_colors(line));
            if line.trim().is_empty() {
                continue;
            }
            inner.recent.push_back(line.clone());
            while inner.recent.len() > KEEP {
                inner.recent.pop_front();
            }
            // A log that cannot be written is not worth failing for.
            let _ = inner.append(&line);
        }
    }

    /// The newest lines kept in memory, oldest first.
    pub fn recent(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.recent.iter().cloned().collect()
    }

    /// The log file, with the one moved aside before it: what earlier runs
    /// wrote too. Empty if there is none.
    pub fn saved(&self) -> String {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(path) = &inner.path else {
            return String::new();
        };
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        read(&aside(path)) + &read(path)
    }
}

impl Inner {
    fn append(&mut self, line: &str) -> std::io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        if self.file.is_some() && self.size > FILE_MAX {
            self.file = None;
            std::fs::rename(&path, aside(&path))?;
        }
        if self.file.is_none() {
            let dir = path.parent().expect("a file in a directory");
            // A `logs` that is a link would send the log elsewhere.
            if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(std::io::Error::other("logs is a link"));
            }
            std::fs::create_dir_all(dir)?;
            let file = open_append(&path)?;
            self.size = file.metadata()?.len();
            self.file = Some(file);
        }
        let file = self.file.as_mut().expect("opened above");
        let written = format!("{line}\n");
        file.write_all(written.as_bytes())?;
        self.size += written.len() as u64;
        Ok(())
    }
}

fn aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

fn open_append(path: &Path) -> std::io::Result<File> {
    let mut open = OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(path)
}

/// `line` without terminal color codes (`ESC [ ... m`).
fn without_colors(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether a name says what follows it is secret.
fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "seed",
        "phrase",
        "words",
        "mnemonic",
        "password",
        "passphrase",
        "secret",
        "preimage",
        "privkey",
        "private",
        "token",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// What of one word of a line is secret, cut out of it.
fn redact_word(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    if ["xprv", "tprv", "yprv", "zprv", "nsec1", "ncryptsec1"]
        .iter()
        .any(|prefix| lower.contains(prefix))
    {
        return CUT.to_owned();
    }
    // `scheme://user:password@host/...`: the credentials go.
    if let Some(at) = word.find("://") {
        let (head, rest) = word.split_at(at + 3);
        let authority = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(userinfo) = rest[..authority].rfind('@') {
            return format!("{head}{CUT}@{}", &rest[userinfo + 1..]);
        }
    }
    word.to_owned()
}

/// `line` with what is secret in it cut out. Whatever follows a name that
/// says it is secret (`seed=`, `password:`) goes with it, to the end of
/// the line: the safe side of a value that has spaces.
pub fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        let next = after.trim_start();
        let space = &after[..after.len() - next.len()];
        // `name=value`, `name="value`, or `name:` with its value after a space.
        let named = word.rfind(['=', ':']).filter(|_| !word.contains("://"));
        if let Some(at) = named.filter(|&at| secret_name(&word[..at])) {
            out.push_str(&word[..=at]);
            out.push_str(CUT);
            return out;
        }
        out.push_str(&redact_word(word));
        out.push_str(space);
        rest = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_keys_and_named_secrets_are_cut_out() {
        assert_eq!(
            redact("proxy socks5://user:pw@127.0.0.1:9050 ok"),
            "proxy socks5://[redacted]@127.0.0.1:9050 ok"
        );
        assert_eq!(
            redact("https://hub.example/api?a=b is up"),
            "https://hub.example/api?a=b is up"
        );
        assert_eq!(
            redact("key tprv8ZgxMBicQKsPd7Uf done"),
            "key [redacted] done"
        );
        assert_eq!(redact("a nsec1qqqqqq b"), "a [redacted] b");
        assert_eq!(
            redact("INFO paying preimage=00ff and then more"),
            "INFO paying preimage=[redacted]"
        );
        assert_eq!(
            redact("WARN restore words: one two three"),
            "WARN restore words:[redacted]"
        );
        // What is public stays, as it helps reading the log.
        let plain = "INFO licash_wallet: sending id=ab12 hub=https://hub.example amount=1000";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn the_newest_lines_are_kept_without_colors_and_the_file_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::in_dir(dir.path());
        log.record("\u{1b}[32m INFO\u{1b}[0m hello\n\nsecond");
        assert_eq!(log.recent(), [" INFO hello", "second"]);
        for n in 0..KEEP + 5 {
            log.record(&format!("line {n}"));
        }
        assert_eq!(log.recent().len(), KEEP);
        assert_eq!(log.recent().last().unwrap(), &format!("line {}", KEEP + 4));

        let big = "x".repeat(10_000);
        for _ in 0..(3 * FILE_MAX / 10_000) {
            log.record(&big);
        }
        let logs = dir.path().join("logs");
        let sizes: Vec<u64> = ["app.log", "app.log.1"]
            .iter()
            .map(|name| std::fs::metadata(logs.join(name)).unwrap().len())
            .collect();
        assert!(sizes.iter().all(|&s| s <= FILE_MAX + 10_001), "{sizes:?}");
        // Nothing else is written, and the saved text is both files'.
        assert_eq!(std::fs::read_dir(&logs).unwrap().count(), 2);
        assert!(log.saved().len() as u64 > FILE_MAX);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_log_in_memory_writes_no_file() {
        let log = Log::new(None);
        log.record("hello");
        assert_eq!(log.recent(), ["hello"]);
        assert_eq!(log.saved(), "");
    }
}
