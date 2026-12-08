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

    #[error(
        "profile `{profile}` is in use by another matrix-chat process (lock: {}); only one process per profile is supported",
        path.display()
    )]
    ProfileLocked { profile: String, path: PathBuf },

    #[error(
        "the saved sync checkpoint in {} is invalid ({reason}); run `sync once --initial` to start over",
        path.display()
    )]
    InvalidSyncCheckpoint { path: PathBuf, reason: &'static str },

    #[error(
        "the homeserver rejected the saved sync checkpoint; run `matrix-chat --profile {profile} sync once --initial` to start over"
    )]
    SyncCheckpointRejected {
        profile: String,
        #[source]
        source: BoxError,
    },

    #[error("could not save the sync checkpoint; synchronization stopped")]
    CheckpointPersist(#[source] Box<AppError>),

    #[error("the homeserver rejected the access token; log out and log in again")]
    SessionRejected(#[source] BoxError),

    #[error("synchronization failed")]
    Sync(#[source] BoxError),

    #[error("could not read the SDK's local state")]
    LocalState(#[source] BoxError),

    #[error("invalid room {kind} `{input}`: {reason}")]
    InvalidRoomId {
        kind: &'static str,
        input: String,
        reason: String,
    },

    #[error(
        "room {room} is not known locally; run `matrix-chat --profile {profile} sync once` first, or check the ID"
    )]
    RoomNotKnown { room: String, profile: String },

    #[error("room {room} was not found on the homeserver")]
    RoomNotFound {
        room: String,
        #[source]
        source: BoxError,
    },

    #[error(
        "joining {room} was refused: {reason} (the room may be private, the invitation withdrawn, or you may be banned)"
    )]
    JoinRejected {
        room: String,
        reason: String,
        #[source]
        source: BoxError,
    },

    #[error("could not join {room}")]
    Join {
        room: String,
        #[source]
        source: BoxError,
    },

    #[error("room {room} is already in the left state; nothing was sent to the homeserver")]
    RoomAlreadyLeft { room: String },

    #[error("cannot leave room {room}: membership is `{membership}`. {reason}")]
    LeaveUnsupported {
        room: String,
        membership: String,
        reason: &'static str,
    },

    #[error(
        "leaving {room} would also leave its predecessor room(s), because the SDK leaves the whole upgrade chain:\n{rooms}\nNothing was left. Re-run with --include-predecessors to leave them all"
    )]
    PredecessorsWouldBeLeft { room: String, rooms: String },

    #[error(
        "room {room} has a cyclic predecessor chain (through {cycle_at}); the SDK's leave operation would not terminate, so it was not called"
    )]
    PredecessorCycle { room: String, cycle_at: String },

    #[error("the homeserver is rate-limiting requests; wait a little and retry")]
    RateLimited(#[source] BoxError),

    #[error("could not leave {room}")]
    Leave {
        room: String,
        #[source]
        source: BoxError,
    },

    #[error(
        "the homeserver accepted leaving {room}, but after synchronizing the room is still `{membership}`"
    )]
    LeaveNotConfirmed { room: String, membership: String },

    #[error("could not listen for Ctrl+C")]
    Signal(#[source] std::io::Error),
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
