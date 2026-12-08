pub mod login;
pub mod logout;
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

/// Makes text from the homeserver (room names, IDs) safe to print: control
/// characters, which could drive the terminal, are replaced.
pub(crate) fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect()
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
}
