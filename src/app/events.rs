//! Application events emitted while synchronizing.
//!
//! Most describe changes to the room list. `MessageReceived` carries one
//! message of the room being watched (`messages watch`) and is the only
//! event with message contents.

use std::collections::BTreeMap;

use matrix_sdk::ruma::OwnedRoomId;
use serde::{Deserialize, Serialize};

use super::models::RoomSummary;
use crate::domain::{ChatMessage, SyncMode};

/// What this client can tell about its connection. The SDK retries failed
/// requests internally without reporting each attempt, so `Connecting` covers
/// both the first request and any retries before a response arrives.
///
/// There is no separate "failed" state: a sync that fails for good ends the
/// loop, which reports `Disconnected` and returns the error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    /// Waiting for the first response (or retrying before it).
    Connecting,
    /// At least one sync response has been processed.
    Connected,
    /// The sync loop ended with an error.
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    /// The sync loop started, from the saved checkpoint or from scratch.
    SyncStarted {
        mode: SyncMode,
    },
    ConnectionStateChanged(ConnectionState),
    RoomAdded(RoomSummary),
    RoomUpdated {
        previous: RoomSummary,
        current: RoomSummary,
    },
    RoomRemoved(OwnedRoomId),
    /// A new message in the watched room. Delivery is at least once: after
    /// a restart, or alongside `messages history`, the same event ID can be
    /// seen again.
    MessageReceived(ChatMessage),
    /// The server left out part of the watched room's timeline (the sync
    /// response was `limited`). The missing messages are not delivered;
    /// they can be read with `messages history`.
    TimelineGap(OwnedRoomId),
    /// The loop stopped because shutdown was requested.
    SyncStopped,
}

/// Compares two room snapshots (keyed by room ID) and returns the changes,
/// in room ID order.
pub fn diff_rooms(
    previous: &BTreeMap<OwnedRoomId, RoomSummary>,
    current: &BTreeMap<OwnedRoomId, RoomSummary>,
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
    use crate::app::models::{EncryptionState, RoomDisplayName, RoomMembership};
    use matrix_sdk::ruma::RoomId;

    fn room(id: &str, name: &str, membership: RoomMembership) -> (OwnedRoomId, RoomSummary) {
        let room_id = RoomId::parse(id).unwrap();
        (
            room_id.clone(),
            RoomSummary {
                display_name: RoomDisplayName::new(name.to_owned(), &room_id),
                room_id,
                membership,
                encryption: EncryptionState::Unknown,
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

    #[test]
    fn room_version_12_ids_are_diffed_like_legacy_ones() {
        let before: BTreeMap<_, _> = [room("!abc", "A", RoomMembership::Invited)].into();
        let after: BTreeMap<_, _> = [room("!abc", "A", RoomMembership::Joined)].into();
        let events = diff_rooms(&before, &after);
        assert!(matches!(
            &events[..],
            [AppEvent::RoomUpdated { current, .. }] if current.room_id == "!abc"
        ));
    }

    #[test]
    fn connection_state_serde() {
        for (state, s) in [
            (ConnectionState::Connecting, "connecting"),
            (ConnectionState::Connected, "connected"),
            (ConnectionState::Disconnected, "disconnected"),
        ] {
            assert_eq!(serde_json::to_value(state).unwrap(), s);
            assert_eq!(
                serde_json::from_value::<ConnectionState>(s.into()).unwrap(),
                state
            );
        }
        assert!(serde_json::from_value::<ConnectionState>("syncing".into()).is_err());
    }
}
