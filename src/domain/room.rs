//! Room domain models. Room IDs are Ruma's `OwnedRoomId`, treated as opaque:
//! legacy (`!opaque:server`) and room version 12 (`!opaque`) IDs are handled
//! the same way, and no server name is ever read from or added to them.

use std::fmt;

use matrix_sdk::ruma::{OwnedRoomId, RoomId};
use serde::{Deserialize, Serialize};

/// What the client knows about one room, taken from the SDK's local state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub room_id: OwnedRoomId,
    pub display_name: RoomDisplayName,
    pub membership: RoomMembership,
    pub encryption: EncryptionState,
}

/// The name shown for a room: the SDK's computed display name, or the room
/// ID when that is empty. Never empty. Arbitrary text chosen by room members,
/// so make it safe before printing it to a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomDisplayName(String);

impl RoomDisplayName {
    /// Uses `computed` unless it is blank, in which case the room ID.
    pub fn new(computed: String, room_id: &RoomId) -> Self {
        if computed.trim().is_empty() {
            Self::fallback(room_id)
        } else {
            Self(computed)
        }
    }

    /// The room ID, for rooms whose name could not be computed.
    pub fn fallback(room_id: &RoomId) -> Self {
        Self(room_id.as_str().to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RoomDisplayName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The user's own membership in a room. Every SDK room state maps to one of
/// these, so there is no `Unknown` variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
        f.write_str(match self {
            Self::Joined => "joined",
            Self::Invited => "invited",
            Self::Left => "left",
            Self::Knocked => "knocked",
            Self::Banned => "banned",
        })
    }
}

/// Encryption state as the SDK knows it. `Unknown` means the SDK has not yet
/// seen enough room state to decide; it does not mean "not encrypted".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncryptionState {
    Encrypted,
    NotEncrypted,
    Unknown,
}

impl fmt::Display for EncryptionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Encrypted => "encrypted",
            Self::NotEncrypted => "not encrypted",
            Self::Unknown => "unknown",
        })
    }
}

/// The result of a successful leave operation. A room that was already left
/// is refused before anything is sent (`AppError::RoomAlreadyLeft`), and a
/// failed follow-up sync is reported next to this result, not instead of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaveRoomResult {
    /// A joined room was left.
    Left,
    /// An invitation was rejected.
    InvitationRejected,
}

impl LeaveRoomResult {
    /// What leaving a room in `membership` does.
    pub fn for_membership(membership: RoomMembership) -> Self {
        match membership {
            RoomMembership::Invited => Self::InvitationRejected,
            _ => Self::Left,
        }
    }
}

impl fmt::Display for LeaveRoomResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Left => "left",
            Self::InvitationRejected => "invitation rejected",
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

/// What `rooms leave` will do, worked out from local state before anything
/// is sent to the homeserver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeavePlan {
    pub room_id: OwnedRoomId,
    /// `Joined` or `Invited`: other states are refused before a plan exists.
    pub previous: RoomMembership,
    /// The room's predecessor chain as known locally, nearest first.
    pub predecessors: Vec<PredecessorRoom>,
    /// Set if the chain continues into a room this client does not know.
    /// The SDK stops there and does not leave it.
    pub unknown_predecessor: Option<OwnedRoomId>,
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
    pub room_id: OwnedRoomId,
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

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::room_id;

    fn predecessor(id: &str, membership: RoomMembership) -> PredecessorRoom {
        PredecessorRoom {
            room_id: RoomId::parse(id).unwrap(),
            membership,
            confirmed_by_tombstone: true,
        }
    }

    #[test]
    fn affected_predecessors_match_what_the_sdk_leaves() {
        let plan = LeavePlan {
            room_id: room_id!("!new").to_owned(),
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
    fn banned_and_knocked_are_counted_as_other() {
        let room = |membership| RoomSummary {
            room_id: room_id!("!r").to_owned(),
            display_name: RoomDisplayName::fallback(room_id!("!r")),
            membership,
            encryption: EncryptionState::Unknown,
        };
        let rooms = [
            room(RoomMembership::Joined),
            room(RoomMembership::Banned),
            room(RoomMembership::Knocked),
        ];
        let counts = RoomCounts::of(&rooms);
        assert_eq!((counts.joined, counts.other), (1, 2));
        assert_eq!(counts.total(), 3);
    }

    #[test]
    fn display_name_falls_back_to_room_id() {
        let id = room_id!("!r:x");
        assert_eq!(RoomDisplayName::new(String::new(), id).as_str(), "!r:x");
        assert_eq!(RoomDisplayName::new("  ".to_owned(), id).as_str(), "!r:x");
        assert_eq!(
            RoomDisplayName::new("Lobby".to_owned(), id).as_str(),
            "Lobby"
        );
        let v12 = room_id!("!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg");
        assert_eq!(
            RoomDisplayName::fallback(v12).as_str(),
            "!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg"
        );
    }

    #[test]
    fn room_ids_legacy_and_v12() {
        for raw in [
            "!opaque_id:matrix.localhost",
            "!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg",
        ] {
            let id: OwnedRoomId = raw.parse().unwrap();
            // Kept exactly as given: nothing appended or normalized.
            assert_eq!(id.as_str(), raw);
            assert_eq!(id, RoomId::parse(raw).unwrap());
            let json = serde_json::to_string(&id).unwrap();
            assert_eq!(json, format!("\"{raw}\""));
            assert_eq!(serde_json::from_str::<OwnedRoomId>(&json).unwrap(), id);
        }
        for bad in [
            "",
            "abc",
            "#alias:matrix.localhost",
            "@alice:matrix.localhost",
        ] {
            assert!(bad.parse::<OwnedRoomId>().is_err(), "accepted {bad:?}");
        }
        assert_ne!(
            "!a:x".parse::<OwnedRoomId>().unwrap(),
            "!a".parse::<OwnedRoomId>().unwrap()
        );
    }

    #[test]
    fn membership_serde() {
        for (m, s) in [
            (RoomMembership::Joined, "joined"),
            (RoomMembership::Invited, "invited"),
            (RoomMembership::Left, "left"),
            (RoomMembership::Knocked, "knocked"),
            (RoomMembership::Banned, "banned"),
        ] {
            assert_eq!(serde_json::to_value(m).unwrap(), s);
            assert_eq!(
                serde_json::from_value::<RoomMembership>(s.into()).unwrap(),
                m
            );
            assert_eq!(m.to_string(), s);
        }
        // Not persisted, so an unknown value is an error, not a guess.
        assert!(serde_json::from_value::<RoomMembership>("leaving".into()).is_err());
    }

    #[test]
    fn encryption_state_serde() {
        for (e, s) in [
            (EncryptionState::Encrypted, "encrypted"),
            (EncryptionState::NotEncrypted, "not_encrypted"),
            (EncryptionState::Unknown, "unknown"),
        ] {
            assert_eq!(serde_json::to_value(e).unwrap(), s);
            assert_eq!(
                serde_json::from_value::<EncryptionState>(s.into()).unwrap(),
                e
            );
        }
        assert_ne!(EncryptionState::Unknown, EncryptionState::NotEncrypted);
        assert!(serde_json::from_value::<EncryptionState>("maybe".into()).is_err());
    }

    #[test]
    fn leave_result_serde_and_mapping() {
        for (r, s) in [
            (LeaveRoomResult::Left, "left"),
            (LeaveRoomResult::InvitationRejected, "invitation_rejected"),
        ] {
            assert_eq!(serde_json::to_value(r).unwrap(), s);
            assert_eq!(
                serde_json::from_value::<LeaveRoomResult>(s.into()).unwrap(),
                r
            );
        }
        assert_eq!(
            LeaveRoomResult::for_membership(RoomMembership::Invited),
            LeaveRoomResult::InvitationRejected
        );
        assert_eq!(
            LeaveRoomResult::for_membership(RoomMembership::Joined),
            LeaveRoomResult::Left
        );
    }
}
