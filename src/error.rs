//! Application-level error type.
//!
//! Every variant carries a message that explains what went wrong and, where
//! useful, what the user can do about it. Error messages never contain
//! passwords, access tokens or store passphrases.

use std::path::PathBuf;

use matrix_sdk::ruma::{OwnedRoomId, OwnedRoomOrAliasId, OwnedUserId};
use thiserror::Error;
use url::Url;

use crate::domain::{HomeserverUrl, PredecessorRoom, ProfileName, RoomMembership, SyncTokenError};

pub type Result<T, E = AppError> = std::result::Result<T, E>;

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("could not determine an application data directory for this platform; pass --data-dir")]
    DataDirUnavailable,

    #[error("the SDK rejected homeserver URL {url}")]
    HomeserverUrlRejected {
        url: HomeserverUrl,
        #[source]
        source: BoxError,
    },

    #[error("homeserver {url} is unreachable; check that it is running and the URL is correct")]
    HomeserverUnreachable {
        url: Url,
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
    ProfileNotFound { profile: ProfileName, path: PathBuf },

    #[error(
        "profile `{profile}` has no saved session ({} is missing); run `matrix-chat --profile {profile} login`",
        path.display()
    )]
    SessionMissing { profile: ProfileName, path: PathBuf },

    #[error(
        "profile `{profile}` is already logged in; run `matrix-chat --profile {profile} logout` first"
    )]
    AlreadyLoggedIn { profile: ProfileName },

    #[error(
        "session metadata in {} is malformed. To start over, delete the profile directory ({}) and log in again; the old device stays registered on the homeserver",
        path.display(),
        path.parent().map_or_else(|| path.display(), |dir| dir.display())
    )]
    SessionMalformed {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error(
        "session metadata in {} has unsupported version {found} (expected {expected}); it was probably written by a newer matrix-chat. Use that version, or delete the profile directory and log in again",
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

    #[error(
        "restored session belongs to {}, but the profile was saved for {expected}",
        .actual.as_ref().map_or("<none>", |u| u.as_str())
    )]
    SessionMismatch {
        expected: OwnedUserId,
        actual: Option<OwnedUserId>,
    },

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
    ProfileLocked { profile: ProfileName, path: PathBuf },

    #[error(
        "the saved sync checkpoint in {} is invalid ({reason}); run `sync once --initial` to start over",
        path.display()
    )]
    InvalidSyncCheckpoint {
        path: PathBuf,
        reason: SyncTokenError,
    },

    #[error(
        "the homeserver rejected the saved sync checkpoint; run `matrix-chat --profile {profile} sync once --initial` to start over"
    )]
    SyncCheckpointRejected {
        profile: ProfileName,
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

    #[error(
        "room {room} is not known locally; run `matrix-chat --profile {profile} sync once` first, or check the ID"
    )]
    RoomNotKnown {
        room: OwnedRoomId,
        profile: ProfileName,
    },

    #[error("room {room} was not found on the homeserver")]
    RoomNotFound {
        room: OwnedRoomOrAliasId,
        #[source]
        source: BoxError,
    },

    #[error(
        "joining {room} was refused: {reason} (the room may be private, the invitation withdrawn, or you may be banned)"
    )]
    JoinRejected {
        room: OwnedRoomOrAliasId,
        reason: String,
        #[source]
        source: BoxError,
    },

    #[error("could not join {room}")]
    Join {
        room: OwnedRoomOrAliasId,
        #[source]
        source: BoxError,
    },

    #[error("room {room} is already in the left state; nothing was sent to the homeserver")]
    RoomAlreadyLeft { room: OwnedRoomId },

    #[error("cannot leave room {room}: membership is `{membership}`. {reason}")]
    LeaveUnsupported {
        room: OwnedRoomId,
        membership: RoomMembership,
        reason: &'static str,
    },

    #[error(
        "leaving {room} would also leave its predecessor room(s), because the SDK leaves the whole upgrade chain:\n{}\nNothing was left. Re-run with --include-predecessors to leave them all",
        describe_predecessors(.rooms)
    )]
    PredecessorsWouldBeLeft {
        room: OwnedRoomId,
        /// The predecessors the SDK would also leave.
        rooms: Vec<PredecessorRoom>,
    },

    #[error(
        "room {room} has a cyclic predecessor chain (through {cycle_at}); the SDK's leave operation would not terminate, so it was not called"
    )]
    PredecessorCycle {
        room: OwnedRoomId,
        cycle_at: OwnedRoomId,
    },

    #[error("the homeserver is rate-limiting requests; wait a little and retry")]
    RateLimited(#[source] BoxError),

    #[error("could not leave {room}")]
    Leave {
        room: OwnedRoomId,
        #[source]
        source: BoxError,
    },

    #[error(
        "the homeserver accepted leaving {room}, but after synchronizing the room is still `{membership}`"
    )]
    LeaveNotConfirmed {
        room: OwnedRoomId,
        membership: RoomMembership,
    },

    #[error("could not listen for Ctrl+C")]
    Signal(#[source] std::io::Error),

    #[error(
        "you are not a joined member of room {room} (membership: `{membership}`); only joined rooms can be read or written"
    )]
    RoomNotJoined {
        room: OwnedRoomId,
        membership: RoomMembership,
    },

    #[error(
        "no synchronization checkpoint is available.\n\nRun:\nmatrix-chat --profile {profile} sync once\n\nThen start message watching."
    )]
    NoSyncCheckpoint { profile: ProfileName },

    #[error(
        "the homeserver rejected the pagination token; use a token printed by a previous `messages history` for this room, or omit --from"
    )]
    InvalidPaginationToken(#[source] BoxError),

    #[error("the history of room {room} is not accessible to you: {reason}")]
    HistoryForbidden {
        room: OwnedRoomId,
        reason: String,
        #[source]
        source: BoxError,
    },

    #[error("could not retrieve the history of room {room}")]
    History {
        room: OwnedRoomId,
        #[source]
        source: BoxError,
    },

    #[error("the homeserver rejected the message to {room}: {reason}. The message was not sent")]
    MessageRejected {
        room: OwnedRoomId,
        reason: String,
        #[source]
        source: BoxError,
    },

    #[error("the message to {room} was not sent: {stage}")]
    MessageNotSent {
        room: OwnedRoomId,
        stage: &'static str,
        #[source]
        source: BoxError,
    },

    #[error(
        "sending the message to {room} failed, and it is unknown whether the homeserver accepted it. It was not retried. Check the room history (`matrix-chat --profile {profile} messages history --room {room}`) before sending it again"
    )]
    MessageSendUncertain {
        room: OwnedRoomId,
        profile: ProfileName,
        #[source]
        source: BoxError,
    },

    #[error("message delivery stopped: {0}")]
    MessageDelivery(&'static str),
}

/// One line per room, for [`AppError::PredecessorsWouldBeLeft`].
fn describe_predecessors(rooms: &[PredecessorRoom]) -> String {
    rooms
        .iter()
        .map(|p| {
            format!(
                "  {} ({}, {})",
                p.room_id,
                p.membership,
                if p.confirmed_by_tombstone {
                    "upgrade confirmed by its tombstone"
                } else {
                    "NOT confirmed by a tombstone: only the newer room's creator claims it"
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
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
