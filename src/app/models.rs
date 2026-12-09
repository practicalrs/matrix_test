//! Application-level models: results of application operations. They carry
//! no Matrix SDK client types, so the CLI never depends on the SDK directly.
//! Room IDs are Ruma's identifier types.

use matrix_sdk::ruma::{OwnedDeviceId, OwnedRoomId, OwnedUserId};

pub use crate::domain::identity::AccessTokenStatus;
pub use crate::domain::message::{
    ChatMessage, MessageBody, MessageEncryptionState, MessageKind, MessageLimit, MessagePage,
    MessagePaginationToken, MessageTimestamp, SendStatus, SentMessage,
};
pub use crate::domain::room::{
    EncryptionState, LeavePlan, LeaveRoomResult, PredecessorRoom, RoomCounts, RoomDisplayName,
    RoomFilter, RoomMembership, RoomSummary,
};
use crate::domain::{HomeserverUrl, ProfileName, SyncMode};

/// A profile's saved session, without its secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub profile: ProfileName,
    pub user_id: OwnedUserId,
    pub device_id: OwnedDeviceId,
    pub homeserver: HomeserverUrl,
}

/// Result of `whoami`: the session restored from local data, and what the
/// homeserver said about its access token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhoamiReport {
    pub session: SessionInfo,
    pub access_token: AccessTokenStatus,
}

/// Result of one `sync once`.
#[derive(Debug, Clone)]
pub struct SyncSummary {
    /// `Initial` if no checkpoint was used (a full initial sync).
    pub mode: SyncMode,
    /// Rooms the sync response carried updates for.
    pub rooms_in_response: RoomCounts,
    /// All rooms in local state after the sync.
    pub local_rooms: RoomCounts,
}

/// Result of `rooms leave`. The homeserver accepted the leave; everything
/// else here describes what the client could observe afterwards.
#[derive(Debug)]
pub struct LeaveOutcome {
    pub room_id: OwnedRoomId,
    pub previous: RoomMembership,
    pub result: LeaveRoomResult,
    /// The room's membership in local state after the leave and the
    /// follow-up sync. `None`: the room is no longer kept locally (the SDK
    /// forgets rejected invitations; a server may forget left rooms).
    pub local_membership: Option<RoomMembership>,
    /// True if the room was gone from local state right after the leave
    /// operation (the SDK forgot it), before the follow-up sync ran. The
    /// sync can record the room again: it carries the user's leave event.
    pub forgotten_before_sync: bool,
    /// Predecessors the SDK tried to leave, with their state afterwards.
    pub predecessors: Vec<PredecessorLeaveOutcome>,
    /// Set if the follow-up sync failed. The leave itself succeeded.
    pub sync_error: Option<crate::error::AppError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PredecessorLeaveOutcome {
    pub room_id: OwnedRoomId,
    pub previous: RoomMembership,
    /// `None`: no longer kept locally.
    pub local_membership: Option<RoomMembership>,
}

impl PredecessorLeaveOutcome {
    /// The SDK only logs a failure to leave a predecessor, so the only
    /// evidence is the local state afterwards.
    pub fn succeeded(&self) -> bool {
        !matches!(
            self.local_membership,
            Some(RoomMembership::Joined | RoomMembership::Invited | RoomMembership::Knocked)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::room_id;

    #[test]
    fn predecessor_success_is_judged_from_local_state() {
        let outcome = |local| PredecessorLeaveOutcome {
            room_id: room_id!("!a").to_owned(),
            previous: RoomMembership::Joined,
            local_membership: local,
        };
        assert!(outcome(Some(RoomMembership::Left)).succeeded());
        assert!(outcome(None).succeeded());
        assert!(!outcome(Some(RoomMembership::Joined)).succeeded());
        assert!(!outcome(Some(RoomMembership::Invited)).succeeded());
    }
}
