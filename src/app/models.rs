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
    /// Any other state the SDK reports, such as `knocked` or `banned`.
    Other(String),
}

impl fmt::Display for RoomMembership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Joined => f.write_str("joined"),
            Self::Invited => f.write_str("invited"),
            Self::Left => f.write_str("left"),
            Self::Other(s) => f.write_str(s),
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
                RoomMembership::Other(_) => counts.other += 1,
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
