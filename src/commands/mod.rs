pub mod login;
pub mod logout;
pub mod messages;
pub mod rooms;
pub mod sync;
pub mod whoami;

use crate::config::ProfilePaths;
use crate::error::{AppError, Result};
use crate::matrix::PersistedClientSession;

/// Loads a profile's session metadata, distinguishing a profile that was
/// never created from one whose session file is missing.
pub(crate) fn load_profile_session(profile: &ProfilePaths) -> Result<PersistedClientSession> {
    if !profile.dir.is_dir() {
        return Err(AppError::ProfileNotFound {
            profile: profile.name.clone(),
            path: profile.dir.clone(),
        });
    }
    PersistedClientSession::load(&profile.session_file, &profile.name)
}

/// Makes text from the homeserver (room names, IDs) safe to print on one
/// line: control characters, which could drive the terminal (ANSI escape
/// sequences start with ESC), and bidirectional overrides, which can make
/// text display in a misleading order, are replaced.
pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if is_unsafe(c) { '\u{FFFD}' } else { c })
        .collect()
}

/// Like [`printable`], but keeps line breaks and tabs, for message bodies.
/// A carriage return is replaced too: it could overwrite the line it is on.
pub(crate) fn printable_multiline(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if is_unsafe(c) => '\u{FFFD}',
            c => c,
        })
        .collect()
}

fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// An error and its causes on one line: `outer: cause: root cause`.
pub(crate) fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn printable_strips_control_characters() {
        assert_eq!(super::printable("Lobby"), "Lobby");
        assert_eq!(super::printable("a\u{1b}[2Jb\n"), "a\u{FFFD}[2Jb\u{FFFD}");
    }

    #[test]
    fn printable_multiline_keeps_line_breaks_only() {
        assert_eq!(
            super::printable_multiline("Hello Bob!\nHow are you? 🚀\tok"),
            "Hello Bob!\nHow are you? 🚀\tok"
        );
        assert_eq!(
            super::printable_multiline("a\u{1b}]0;title\u{7}b\r\nc"),
            "a\u{FFFD}]0;title\u{FFFD}b\u{FFFD}\nc"
        );
        assert_eq!(super::printable_multiline("x\u{9b}31m"), "x\u{FFFD}31m");
        assert_eq!(super::printable("abc\u{202E}fed"), "abc\u{FFFD}fed");
    }
}
