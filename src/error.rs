//! Application-level error type.
//!
//! Every variant carries a message that explains what went wrong and, where
//! useful, what the user can do about it. Error messages never contain
//! passwords, access tokens or store passphrases.

use std::path::PathBuf;

use thiserror::Error;

pub type Result<T, E = AppError> = std::result::Result<T, E>;

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("invalid profile name `{0}`: use 1-64 characters from a-z, A-Z, 0-9, `-` and `_`")]
    InvalidProfileName(String),

    #[error("could not determine an application data directory for this platform; pass --data-dir")]
    DataDirUnavailable,

    #[error("invalid homeserver URL `{url}`: {reason}")]
    InvalidHomeserverUrl { url: String, reason: String },

    #[error("homeserver {url} is unreachable; check that it is running and the URL is correct")]
    HomeserverUnreachable {
        url: String,
        #[source]
        source: BoxError,
    },

    #[error("invalid username or password")]
    InvalidCredentials,

    #[error("authentication failed")]
    Authentication(#[source] BoxError),

    #[error(
        "profile `{profile}` does not exist (looked in {}); run `matrix-chat --profile {profile} login` first",
        path.display()
    )]
    ProfileNotFound { profile: String, path: PathBuf },

    #[error(
        "profile `{profile}` has no saved session ({} is missing); run `matrix-chat --profile {profile} login`",
        path.display()
    )]
    SessionMissing { profile: String, path: PathBuf },

    #[error(
        "profile `{profile}` is already logged in; run `matrix-chat --profile {profile} logout` first"
    )]
    AlreadyLoggedIn { profile: String },

    #[error("session metadata in {} is malformed; the profile must be logged in again", path.display())]
    SessionMalformed {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error(
        "session metadata in {} has unsupported version {found} (expected {expected})",
        path.display()
    )]
    UnsupportedSessionVersion {
        path: PathBuf,
        found: u32,
        expected: u32,
    },

    #[error("could not open the SDK store at {}", path.display())]
    StoreOpen {
        path: PathBuf,
        #[source]
        source: BoxError,
    },

    #[error("could not restore the Matrix session")]
    SessionRestore(#[source] BoxError),

    #[error("restored session belongs to {actual}, but the profile was saved for {expected}")]
    SessionMismatch { expected: String, actual: String },

    #[error(
        "logout failed; local session data was kept in {}. Retry when the homeserver is reachable",
        profile_dir.display()
    )]
    Logout {
        profile_dir: PathBuf,
        #[source]
        source: BoxError,
    },

    #[error("permission denied while {action} {}; check the directory owner and permissions", path.display())]
    PermissionDenied {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("I/O error while {action} {}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("could not read the password from the terminal")]
    PasswordInput(#[source] std::io::Error),

    #[error("could not serialize session metadata")]
    Serialize(#[source] serde_json::Error),
}

impl AppError {
    /// Classifies a filesystem error, separating permission problems so the
    /// user gets a more specific hint.
    pub fn io(action: &'static str, path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        let path = path.into();
        if source.kind() == std::io::ErrorKind::PermissionDenied {
            AppError::PermissionDenied {
                action,
                path,
                source,
            }
        } else {
            AppError::Io {
                action,
                path,
                source,
            }
        }
    }
}
