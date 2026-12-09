pub mod login;
pub mod logout;
pub mod messages;
pub mod rooms;
pub mod sync;
pub mod whoami;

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

/// An error and its causes, `outer: cause: root cause`, safe to print.
///
/// Error messages can carry text from the homeserver (the reason a join or
/// a message was refused, and response text in SDK errors), so they are
/// filtered like any other remote text.
pub(crate) fn error_chain(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    printable_multiline(&text)
}

/// The report printed when a command fails: the error, then one
/// `caused by:` line per source. Filtered like [`error_chain`].
pub fn error_report(err: &dyn std::error::Error) -> String {
    let mut text = format!("error: {err}");
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str("\n  caused by: ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    printable_multiline(&text)
}

#[cfg(test)]
mod tests {
    use crate::error::AppError;
    use matrix_sdk::ruma::owned_room_id;

    #[test]
    fn error_reports_filter_remote_text() {
        let err = AppError::JoinRejected {
            room: owned_room_id!("!r:x").into(),
            reason: "M_FORBIDDEN: \u{1b}[2J\u{1b}]0;pwned\u{7}".to_owned(),
            source: std::io::Error::other("cause with \u{1b}[31m escape").into(),
        };
        for text in [super::error_report(&err), super::error_chain(&err)] {
            assert!(!text.contains('\u{1b}'), "{text:?}");
            assert!(!text.contains('\u{7}'), "{text:?}");
            assert!(text.contains("M_FORBIDDEN"), "{text:?}");
            assert!(text.contains("cause with"), "{text:?}");
        }
        let report = super::error_report(&err);
        assert!(report.starts_with("error: joining !r:x was refused"));
        assert!(report.contains("\n  caused by: cause with"));
    }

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
