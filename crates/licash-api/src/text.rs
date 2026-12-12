//! Text a peer supplies, made safe to show a person: as a terminal shows
//! it ([`terminal`], [`TerminalWriter`]), and as the wallet keeps what a
//! hub says ([`remote`]).

/// The most characters of a message a peer supplies that a wallet keeps.
pub const MAX_REMOTE: usize = 512;

/// Human output must not execute control sequences supplied by a peer,
/// nor reorder or hide what it shows: bidirectional overrides and
/// isolates, and characters of no width, are shown escaped as controls
/// are. Preserve the layout's newlines and tabs, and ordinary Unicode text.
pub fn terminal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if (c.is_control() && c != '\n' && c != '\t') || unseen(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// A message a peer supplied, as a wallet may keep, log and show it: each
/// control character, and each that [`terminal`] would escape, replaced by
/// U+FFFD, and no more than [`MAX_REMOTE`] characters, the last an
/// ellipsis if it was cut.
pub fn remote(text: &str) -> String {
    let mut out: String = text
        .chars()
        .take(MAX_REMOTE + 1)
        .map(|c| {
            if c.is_control() || unseen(c) {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect();
    if out.chars().count() > MAX_REMOTE {
        out = out.chars().take(MAX_REMOTE - 1).collect();
        out.push('…');
    }
    out
}

/// Whether `c` changes the order text shows in, or shows as nothing.
fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// The text tracing formatter writes UTF-8 chunks. Keep warnings visible
/// without allowing peer-supplied fields to execute terminal controls.
pub struct TerminalWriter<W>(pub W);

impl<W: std::io::Write> std::io::Write for TerminalWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let text = std::str::from_utf8(bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        self.0.write_all(terminal(text).as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_controls_are_literal_but_unicode_and_layout_survive() {
        assert_eq!(terminal("José\n\tpaid"), "José\n\tpaid");
        assert_eq!(
            terminal("\u{1b}[2J\r\u{7}\u{9b}"),
            "\\u{1b}[2J\\r\\u{7}\\u{9b}"
        );
    }

    #[test]
    fn text_reordered_or_unseen_is_shown_escaped() {
        assert_eq!(
            terminal("pay \u{202e}tas 0001\u{202c} to a\u{200b}b\u{2067}c\u{feff}"),
            "pay \\u{202e}tas 0001\\u{202c} to a\\u{200b}b\\u{2067}c\\u{feff}"
        );
        assert_eq!(terminal("שלום مرحبا 1 000 sat"), "שלום مرحبا 1 000 sat");
    }

    #[test]
    fn diagnostic_text_is_escaped_without_suppressing_warnings() {
        use std::io::Write;
        let mut writer = TerminalWriter(Vec::new());
        writer
            .write_all("WARN José: \u{1b}[2J\u{9b}clear\n".as_bytes())
            .unwrap();
        writer.flush().unwrap();
        assert_eq!(
            String::from_utf8(writer.0).unwrap(),
            "WARN José: \\u{1b}[2J\\u{9b}clear\n"
        );
    }

    #[test]
    fn a_remote_message_loses_controls_and_hidden_order_and_keeps_words() {
        let hostile = "refused\u{1b}[2J\u{1b}]8;;http://evil\u{7}x\u{1b}]52;c;AAAA\u{7}\r\n\
                       \u{9b}31m \u{202e}tas\u{2066}\u{200b}\u{feff}\u{7f}";
        let clean = remote(hostile);
        assert!(
            !clean.chars().any(|c| c.is_control() || unseen(c)),
            "{clean:?}"
        );
        assert!(clean.starts_with("refused"), "{clean:?}");
        assert_eq!(
            remote("José paid 1 000 sat, שלום"),
            "José paid 1 000 sat, שלום"
        );
    }

    #[test]
    fn a_remote_message_is_capped_with_an_ellipsis() {
        let exact = "a".repeat(MAX_REMOTE);
        assert_eq!(remote(&exact), exact);
        let cut = remote(&"a".repeat(MAX_REMOTE + 1));
        assert_eq!(cut.chars().count(), MAX_REMOTE);
        assert!(cut.ends_with("a…"), "{cut:?}");
        assert_eq!(remote(&"é".repeat(100_000)).chars().count(), MAX_REMOTE);
    }
}
