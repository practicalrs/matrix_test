//! Application-level room models. They carry no Matrix SDK types, so the
//! CLI never depends on the SDK directly.

use std::fmt;

/// What the client knows about one room, taken from the SDK's local state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub room_id: String,
    /// The SDK's computed display name, or the room ID if it has none.
    pub display_name: String,
    pub membership: RoomMembership,
    pub encryption: RoomEncryptionState,
}

/// The user's own membership in a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomMembership {
    Joined,
    Invited,
    Left,
    /// The user asked to join and is waiting for approval.
    Knocked,
    /// The user is banned from the room.
    Banned,
}

impl fmt::Display for RoomMembership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Joined => f.write_str("joined"),
            Self::Invited => f.write_str("invited"),
            Self::Left => f.write_str("left"),
            Self::Knocked => f.write_str("knocked"),
            Self::Banned => f.write_str("banned"),
        }
    }
}

/// Encryption state as the SDK knows it. `Unknown` means the SDK has not yet
/// seen enough room state to decide; it does not mean "not encrypted".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomEncryptionState {
    Encrypted,
    NotEncrypted,
    Unknown,
}

impl fmt::Display for RoomEncryptionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Encrypted => "encrypted",
            Self::NotEncrypted => "not encrypted",
            Self::Unknown => "unknown",
        })
    }
}

/// Which rooms to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoomFilter {
    #[default]
    All,
    Joined,
    Invited,
    Left,
}

/// Room counts by membership, for summaries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoomCounts {
    pub joined: usize,
    pub invited: usize,
    pub left: usize,
    pub other: usize,
}

impl RoomCounts {
    pub fn of<'a>(rooms: impl IntoIterator<Item = &'a RoomSummary>) -> Self {
        let mut counts = Self::default();
        for room in rooms {
            match room.membership {
                RoomMembership::Joined => counts.joined += 1,
                RoomMembership::Invited => counts.invited += 1,
                RoomMembership::Left => counts.left += 1,
                RoomMembership::Knocked | RoomMembership::Banned => counts.other += 1,
            }
        }
        counts
    }

    pub fn total(&self) -> usize {
        self.joined + self.invited + self.left + self.other
    }
}

/// Result of one `sync once`.
#[derive(Debug, Clone)]
pub struct SyncSummary {
    /// True if no checkpoint was used (a full initial sync).
    pub initial: bool,
    /// Rooms the sync response carried updates for.
    pub rooms_in_response: RoomCounts,
    /// All rooms in local state after the sync.
    pub local_rooms: RoomCounts,
}

/// What `rooms leave` will do, worked out from local state before anything
/// is sent to the homeserver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeavePlan {
    pub room_id: String,
    /// `Joined` or `Invited`: other states are refused before a plan exists.
    pub previous: RoomMembership,
    /// The room's predecessor chain as known locally, nearest first.
    pub predecessors: Vec<PredecessorRoom>,
    /// Set if the chain continues into a room this client does not know.
    /// The SDK stops there and does not leave it.
    pub unknown_predecessor: Option<String>,
}

impl LeavePlan {
    /// Predecessors the SDK's leave operation will also try to leave.
    pub fn affected_predecessors(&self) -> impl Iterator<Item = &PredecessorRoom> {
        self.predecessors.iter().filter(|p| p.will_be_left())
    }
}

/// A room named as a predecessor in its successor's `m.room.create` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PredecessorRoom {
    pub room_id: String,
    pub membership: RoomMembership,
    /// True if this room's `m.room.tombstone` points at the next room in the
    /// chain, so both rooms agree about the upgrade. False means the link
    /// rests only on the successor's create event, which its creator chose.
    pub confirmed_by_tombstone: bool,
}

impl PredecessorRoom {
    /// The SDK leaves predecessors that are joined, invited or knocked.
    pub fn will_be_left(&self) -> bool {
        matches!(
            self.membership,
            RoomMembership::Joined | RoomMembership::Invited | RoomMembership::Knocked
        )
    }
}

/// The application-level result of a successful leave operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveRoomResult {
    /// A joined room was left.
    Left,
    /// An invitation was rejected.
    InvitationRejected,
}

/// Result of `rooms leave`. The homeserver accepted the leave; everything
/// else here describes what the client could observe afterwards.
#[derive(Debug)]
pub struct LeaveOutcome {
    pub room_id: String,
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
    pub room_id: String,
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

    fn predecessor(id: &str, membership: RoomMembership) -> PredecessorRoom {
        PredecessorRoom {
            room_id: id.to_owned(),
            membership,
            confirmed_by_tombstone: true,
        }
    }

    #[test]
    fn affected_predecessors_match_what_the_sdk_leaves() {
        let plan = LeavePlan {
            room_id: "!new".to_owned(),
            previous: RoomMembership::Joined,
            predecessors: vec![
                predecessor("!a", RoomMembership::Joined),
                predecessor("!b", RoomMembership::Left),
                predecessor("!c", RoomMembership::Invited),
                predecessor("!d", RoomMembership::Banned),
                predecessor("!e", RoomMembership::Knocked),
            ],
            unknown_predecessor: None,
        };
        let ids: Vec<_> = plan
            .affected_predecessors()
            .map(|p| p.room_id.as_str())
            .collect();
        assert_eq!(ids, ["!a", "!c", "!e"]);
    }

    #[test]
    fn predecessor_success_is_judged_from_local_state() {
        let outcome = |local| PredecessorLeaveOutcome {
            room_id: "!a".to_owned(),
            previous: RoomMembership::Joined,
            local_membership: local,
        };
        assert!(outcome(Some(RoomMembership::Left)).succeeded());
        assert!(outcome(None).succeeded());
        assert!(!outcome(Some(RoomMembership::Joined)).succeeded());
        assert!(!outcome(Some(RoomMembership::Invited)).succeeded());
    }

    #[test]
    fn banned_and_knocked_are_counted_as_other() {
        let room = |membership| RoomSummary {
            room_id: "!r".to_owned(),
            display_name: "r".to_owned(),
            membership,
            encryption: RoomEncryptionState::Unknown,
        };
        let rooms = [
            room(RoomMembership::Joined),
            room(RoomMembership::Banned),
            room(RoomMembership::Knocked),
        ];
        let counts = RoomCounts::of(&rooms);
        assert_eq!((counts.joined, counts.other), (1, 2));
    }
}
