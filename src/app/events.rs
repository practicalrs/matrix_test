//! Application events emitted while synchronizing.
//!
//! They describe changes to the room list, not individual Matrix events, and
//! never carry message contents.

use std::collections::BTreeMap;

use super::models::RoomSummary;

/// What this client can tell about its connection. The SDK retries failed
/// requests internally without reporting each attempt, so `Connecting` covers
/// both the first request and any retries before a response arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    /// The sync loop started. `resumed` is true when a saved checkpoint is
    /// used, false for an initial sync.
    SyncStarted {
        resumed: bool,
    },
    ConnectionStateChanged(ConnectionState),
    RoomAdded(RoomSummary),
    RoomUpdated {
        previous: RoomSummary,
        current: RoomSummary,
    },
    RoomRemoved(String),
    /// The loop stopped because shutdown was requested.
    SyncStopped,
}

/// Compares two room snapshots (keyed by room ID) and returns the changes,
/// in room ID order.
pub fn diff_rooms(
    previous: &BTreeMap<String, RoomSummary>,
    current: &BTreeMap<String, RoomSummary>,
) -> Vec<AppEvent> {
    let mut events = Vec::new();
    for (id, room) in current {
        match previous.get(id) {
            None => events.push(AppEvent::RoomAdded(room.clone())),
            Some(old) if old != room => events.push(AppEvent::RoomUpdated {
                previous: old.clone(),
                current: room.clone(),
            }),
            Some(_) => {}
        }
    }
    for id in previous.keys() {
        if !current.contains_key(id) {
            events.push(AppEvent::RoomRemoved(id.clone()));
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::{RoomEncryptionState, RoomMembership};

    fn room(id: &str, name: &str, membership: RoomMembership) -> (String, RoomSummary) {
        (
            id.to_owned(),
            RoomSummary {
                room_id: id.to_owned(),
                display_name: name.to_owned(),
                membership,
                encryption: RoomEncryptionState::Unknown,
            },
        )
    }

    #[test]
    fn unchanged_snapshot_produces_no_events() {
        let a: BTreeMap<_, _> = [room("!a:x", "A", RoomMembership::Joined)].into();
        assert!(diff_rooms(&a, &a.clone()).is_empty());
    }

    #[test]
    fn detects_added_updated_and_removed_rooms() {
        let before: BTreeMap<_, _> = [
            room("!a:x", "A", RoomMembership::Invited),
            room("!b:x", "B", RoomMembership::Joined),
        ]
        .into();
        let after: BTreeMap<_, _> = [
            room("!a:x", "A", RoomMembership::Joined),
            room("!c:x", "C", RoomMembership::Invited),
        ]
        .into();
        let events = diff_rooms(&before, &after);
        assert_eq!(events.len(), 3);
        assert!(matches!(
            &events[0],
            AppEvent::RoomUpdated { previous, current }
                if previous.membership == RoomMembership::Invited
                    && current.membership == RoomMembership::Joined
        ));
        assert!(matches!(&events[1], AppEvent::RoomAdded(r) if r.room_id == "!c:x"));
        assert!(matches!(&events[2], AppEvent::RoomRemoved(id) if id == "!b:x"));
    }
}
