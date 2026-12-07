//! The worker's log: the newest lines of the `tracing` output of the wallet
//! core and the worker, in memory, for Settings to show and save, as the
//! desktop host's log keeps them (`apps/desktop/host/src/log.rs`). Nothing is
//! written to a file: a page that is closed takes its log with it.
//!
//! None of what the core logs is a secret (ids, hubs' addresses, amounts,
//! errors); as a second line of defense each line is made safe first
//! ([`redact`], the same rules as the desktop's: credentials in a URL,
//! extended private keys, Nostr secret keys, and the value of anything named
//! like a seed, a password or a preimage are cut out).

use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
};

/// How many of the newest lines are kept.
const KEEP: usize = 300;

/// What a line shows in place of what was cut out.
const CUT: &str = "[redacted]";

/// The newest lines, oldest first.
#[derive(Default)]
pub struct Log {
    lines: Mutex<VecDeque<String>>,
}

impl Log {
    pub const fn new() -> Self {
        Self {
            lines: Mutex::new(VecDeque::new()),
        }
    }

    /// The lines of `text` (what one event wrote), made safe, kept.
    pub fn record(&self, text: &str) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        for line in text.lines().map(redact).filter(|l| !l.trim().is_empty()) {
            lines.push_back(line);
            while lines.len() > KEEP {
                lines.pop_front();
            }
        }
    }

    pub fn recent(&self) -> Vec<String> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().cloned().collect()
    }
}

/// The log of the worker.
pub static LOG: Log = Log::new();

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
/// says it is secret (`seed=`, `password:`) goes with it, to the end of the
/// line: the safe side of a value that has spaces.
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

/// The log of `tracing` events, as the page's file of logs says them.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod events {
    use std::{
        fmt::{self, Write as _},
        sync::atomic::{AtomicU64, Ordering},
    };

    use tracing::{
        field::{Field, Visit},
        level_filters::LevelFilter,
        span, Event, Level, Metadata, Subscriber,
    };
    use web_time::{SystemTime, UNIX_EPOCH};

    use super::LOG;

    struct Ring;

    /// An event's message, then its other fields as `name=value`.
    struct Line(String);

    impl Visit for Line {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            let _ = if field.name() == "message" {
                write!(self.0, " {value:?}")
            } else {
                write!(self.0, " {}={value:?}", field.name())
            };
        }
    }

    impl Subscriber for Ring {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            *metadata.level() <= Level::INFO
        }

        fn max_level_hint(&self) -> Option<LevelFilter> {
            Some(LevelFilter::INFO)
        }

        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            span::Id::from_u64(NEXT.fetch_add(1, Ordering::Relaxed))
        }

        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

        fn event(&self, event: &Event<'_>) {
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let meta = event.metadata();
            let mut line = Line(format!("{at} {:>5} {}:", meta.level(), meta.target()));
            event.record(&mut line);
            LOG.record(&line.0);
        }

        fn enter(&self, _: &span::Id) {}

        fn exit(&self, _: &span::Id) {}
    }

    /// Keep the events of the worker, from the information level up, in
    /// [`LOG`]. Once: a log kept already is left as it is.
    pub fn install() {
        let _ = tracing::subscriber::set_global_default(Ring);
    }
}

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub use events::install;

/// The first line of an exported log: the build that wrote it, by
/// `version` and the commit (`LICASH_REVISION` at build time) if it has
/// one.
pub fn build_line(version: &str, revision: Option<&str>) -> String {
    let revision = revision.map(str::trim).filter(|rev| !rev.is_empty());
    format!(
        "Licash web {version} ({})",
        revision.unwrap_or("unknown commit")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_line_says_the_commit_or_that_there_is_none() {
        assert_eq!(
            build_line("0.0.1", Some("abc1234")),
            "Licash web 0.0.1 (abc1234)"
        );
        assert_eq!(
            build_line("0.0.1", Some(" abc1234\n")),
            "Licash web 0.0.1 (abc1234)"
        );
        for none in [None, Some(""), Some("  \n")] {
            assert_eq!(
                build_line("0.0.1", none),
                "Licash web 0.0.1 (unknown commit)"
            );
        }
    }

    #[test]
    fn credentials_keys_and_named_secrets_are_cut_out() {
        assert_eq!(
            redact("proxy socks5://user:pw@127.0.0.1:9050 ok"),
            "proxy socks5://[redacted]@127.0.0.1:9050 ok"
        );
        assert_eq!(
            redact("key tprv8ZgxMBicQKsPd7Uf done"),
            "key [redacted] done"
        );
        assert_eq!(
            redact("INFO paying preimage=00ff and then more"),
            "INFO paying preimage=[redacted]"
        );
        assert_eq!(
            redact("WARN restore words: one two three"),
            "WARN restore words:[redacted]"
        );
        let plain = "1 INFO licash_wallet: sending id=ab12 hub=https://hub.example amount=1000";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn only_the_newest_lines_are_kept_and_blank_ones_are_not() {
        let log = Log::new();
        log.record("hello\n\nsecond seed=abc def");
        assert_eq!(log.recent(), ["hello", "second seed=[redacted]"]);
        for n in 0..KEEP + 5 {
            log.record(&format!("line {n}"));
        }
        assert_eq!(log.recent().len(), KEEP);
        assert_eq!(log.recent().last().unwrap(), &format!("line {}", KEEP + 4));
    }
}
