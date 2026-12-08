//! Room discovery and joining through the Matrix SDK.
//!
//! Everything here reads the SDK's local state (filled by sync) except
//! `join` and `leave`, which call the homeserver through the SDK.

use std::collections::{BTreeMap, BTreeSet};

use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::{OwnedRoomId, OwnedRoomOrAliasId, OwnedServerName, RoomId, RoomOrAliasId};
use matrix_sdk::{Client, EncryptionState, Room, RoomDisplayName, RoomState};

use crate::app::models::{
    LeavePlan, PredecessorRoom, RoomEncryptionState, RoomFilter, RoomMembership, RoomSummary,
};
use crate::error::{AppError, Result};

/// Lists rooms from local state, sorted by display name then room ID.
pub async fn list(client: &Client, filter: RoomFilter) -> Vec<RoomSummary> {
    let rooms = match filter {
        RoomFilter::All => client.rooms(),
        RoomFilter::Joined => client.joined_rooms(),
        RoomFilter::Invited => client.invited_rooms(),
        RoomFilter::Left => client.left_rooms(),
    };
    let mut out = Vec::with_capacity(rooms.len());
    for room in &rooms {
        out.push(summarize(room).await);
    }
    out.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
            .then_with(|| a.room_id.cmp(&b.room_id))
    });
    out
}

/// All known rooms keyed by room ID, for change detection.
pub async fn snapshot(client: &Client) -> BTreeMap<String, RoomSummary> {
    let mut map = BTreeMap::new();
    for room in client.rooms() {
        let summary = summarize(&room).await;
        map.insert(summary.room_id.clone(), summary);
    }
    map
}

/// Looks a room up in local state.
pub async fn get(client: &Client, room_id: &RoomId) -> Option<RoomSummary> {
    let room = client.get_room(room_id)?;
    Some(summarize(&room).await)
}

/// Like `get`, but if the SDK does not know the encryption state of a joined
/// room yet, asks the homeserver through `Room::latest_encryption_state`.
/// Plain sync only confirms encryption when an `m.room.encryption` event is
/// seen, so unencrypted rooms otherwise stay `Unknown`. On failure the state
/// stays `Unknown`.
pub async fn get_with_encryption(client: &Client, room_id: &RoomId) -> Option<RoomSummary> {
    let room = client.get_room(room_id)?;
    let mut summary = summarize(&room).await;
    if summary.encryption == RoomEncryptionState::Unknown
        && summary.membership == RoomMembership::Joined
    {
        match room.latest_encryption_state().await {
            Ok(state) => summary.encryption = encryption(&state),
            Err(e) => {
                tracing::warn!(room_id = %summary.room_id, error = %e, "could not fetch room encryption state");
            }
        }
    }
    Some(summary)
}

/// Converts an SDK room into the application model.
pub async fn summarize(room: &Room) -> RoomSummary {
    let room_id = room.room_id().to_string();
    // `display_name` returns the SDK's cached name, computing it from room
    // state and heroes if needed.
    let display_name = match room.display_name().await {
        Ok(name) => display_name_or_id(name, &room_id),
        Err(e) => {
            tracing::warn!(room_id = %room_id, error = %e, "could not compute room display name");
            room_id.clone()
        }
    };
    RoomSummary {
        display_name,
        membership: membership(room.state()),
        encryption: encryption(&room.encryption_state()),
        room_id,
    }
}

fn display_name_or_id(name: RoomDisplayName, room_id: &str) -> String {
    let name = match name {
        RoomDisplayName::Named(s)
        | RoomDisplayName::Aliased(s)
        | RoomDisplayName::Calculated(s)
        | RoomDisplayName::EmptyWas(s) => s,
        RoomDisplayName::Empty => String::new(),
    };
    if name.trim().is_empty() {
        room_id.to_owned()
    } else {
        name
    }
}

fn membership(state: RoomState) -> RoomMembership {
    match state {
        RoomState::Joined => RoomMembership::Joined,
        RoomState::Invited => RoomMembership::Invited,
        RoomState::Left => RoomMembership::Left,
        RoomState::Knocked => RoomMembership::Knocked,
        RoomState::Banned => RoomMembership::Banned,
    }
}

/// The user's membership, telling a ban apart from a leave. `/sync` puts
/// rooms the user was banned from in its `leave` section, and the SDK marks
/// them `Left`; the user's own member event in room state says `ban`.
async fn own_membership(client: &Client, room: &Room) -> RoomMembership {
    let state = room.state();
    if state != RoomState::Left {
        return membership(state);
    }
    let Some(user_id) = client.user_id() else {
        return RoomMembership::Left;
    };
    match room.get_member_no_sync(user_id).await {
        Ok(Some(member)) if *member.membership() == MembershipState::Ban => RoomMembership::Banned,
        Ok(_) => RoomMembership::Left,
        Err(e) => {
            tracing::warn!(room_id = %room.room_id(), error = %e, "could not read own member event");
            RoomMembership::Left
        }
    }
}

fn encryption(state: &EncryptionState) -> RoomEncryptionState {
    // `is_encrypted` also covers the SDK's optional state-encryption variant.
    if state.is_encrypted() {
        RoomEncryptionState::Encrypted
    } else if matches!(state, EncryptionState::NotEncrypted) {
        RoomEncryptionState::NotEncrypted
    } else {
        RoomEncryptionState::Unknown
    }
}

/// Parses `!room:server`.
pub fn parse_room_id(input: &str) -> Result<OwnedRoomId> {
    RoomId::parse(input).map_err(|e| AppError::InvalidRoomId {
        kind: "ID",
        input: input.to_owned(),
        reason: e.to_string(),
    })
}

/// Parses `!room:server` or `#alias:server`.
pub fn parse_room_or_alias(input: &str) -> Result<OwnedRoomOrAliasId> {
    RoomOrAliasId::parse(input).map_err(|e| AppError::InvalidRoomId {
        kind: "ID or alias",
        input: input.to_owned(),
        reason: e.to_string(),
    })
}

/// Joins a room by ID or alias (this also accepts a pending invitation) and
/// returns the joined room's ID.
pub async fn join(
    client: &Client,
    target: &RoomOrAliasId,
    via: &[OwnedServerName],
) -> Result<OwnedRoomId> {
    tracing::info!(room = %target, "joining room");
    let room = client
        .join_room_by_id_or_alias(target, via)
        .await
        .map_err(|e| map_join_error(e, target, client.homeserver().as_str()))?;
    tracing::info!(room_id = %room.room_id(), "room joined");
    Ok(room.room_id().to_owned())
}

fn map_join_error(e: matrix_sdk::Error, target: &RoomOrAliasId, homeserver: &str) -> AppError {
    let room = target.to_string();
    let message = e
        .as_client_api_error()
        .map(|api| api.to_string())
        .unwrap_or_default();
    match e.client_api_error_kind() {
        Some(ErrorKind::NotFound) => AppError::RoomNotFound {
            room,
            source: Box::new(e),
        },
        Some(ErrorKind::Forbidden) => AppError::JoinRejected {
            room,
            reason: if message.is_empty() {
                "permission denied".to_owned()
            } else {
                message
            },
            source: Box::new(e),
        },
        Some(ErrorKind::UnknownToken { .. }) => AppError::SessionRejected(Box::new(e)),
        _ if super::synchronization::is_network_error(&e) => AppError::HomeserverUnreachable {
            url: homeserver.to_owned(),
            source: Box::new(e),
        },
        _ => AppError::Join {
            room,
            source: Box::new(e),
        },
    }
}

/// Works out from local state what `Room::leave` would touch. `Ok(None)` if
/// the room is not known locally.
///
/// `Room::leave` walks the chain of `m.room.create` predecessors through the
/// rooms the client knows, and leaves every one that is joined, invited or
/// knocked. This walk mirrors it, so the caller can show or refuse it first.
/// Unlike the SDK's walk, it stops on a cycle: the SDK's loop would never end.
pub async fn leave_plan(client: &Client, room_id: &RoomId) -> Result<Option<LeavePlan>> {
    let Some(room) = client.get_room(room_id) else {
        return Ok(None);
    };
    let mut seen = BTreeSet::from([room.room_id().to_owned()]);
    let mut predecessors = Vec::new();
    let mut unknown_predecessor = None;
    let mut current = room.clone();
    while let Some(predecessor) = current.predecessor_room() {
        if !seen.insert(predecessor.room_id.clone()) {
            return Err(AppError::PredecessorCycle {
                room: room_id.to_string(),
                cycle_at: predecessor.room_id.to_string(),
            });
        }
        let Some(previous) = client.get_room(&predecessor.room_id) else {
            unknown_predecessor = Some(predecessor.room_id.to_string());
            break;
        };
        predecessors.push(PredecessorRoom {
            room_id: previous.room_id().to_string(),
            membership: membership(previous.state()),
            confirmed_by_tombstone: previous
                .successor_room()
                .is_some_and(|s| s.room_id == current.room_id()),
        });
        current = previous;
    }
    Ok(Some(LeavePlan {
        room_id: room_id.to_string(),
        previous: own_membership(client, &room).await,
        predecessors,
        unknown_predecessor,
    }))
}

/// Leaves a joined room or rejects an invitation through `Room::leave`.
///
/// The caller checks the membership first: `Room::leave` returns `Ok` without
/// sending anything for a left or banned room. The SDK also leaves
/// predecessor rooms, and treats an `M_FORBIDDEN` answer as "already left".
pub async fn leave(client: &Client, room_id: &RoomId) -> Result<()> {
    let room = client.get_room(room_id).ok_or_else(|| AppError::Leave {
        room: room_id.to_string(),
        source: "the room disappeared from local state".into(),
    })?;
    let state = room.state();
    if !matches!(state, RoomState::Joined | RoomState::Invited) {
        return Err(AppError::LeaveUnsupported {
            room: room_id.to_string(),
            membership: membership(state).to_string(),
            reason: "Only joined rooms and invitations can be left.",
        });
    }
    tracing::info!(room_id = %room_id, "leave operation started");
    match room.leave().await {
        Ok(()) => {
            tracing::info!(room_id = %room_id, "leave operation succeeded");
            Ok(())
        }
        Err(e) => {
            tracing::warn!(room_id = %room_id, error = %e, "leave operation failed");
            Err(map_leave_error(e, room_id, client.homeserver().as_str()))
        }
    }
}

fn map_leave_error(e: matrix_sdk::Error, room_id: &RoomId, homeserver: &str) -> AppError {
    let room = room_id.to_string();
    match e.client_api_error_kind() {
        Some(ErrorKind::UnknownToken { .. }) => AppError::SessionRejected(Box::new(e)),
        Some(ErrorKind::LimitExceeded(_)) => AppError::RateLimited(Box::new(e)),
        _ if super::synchronization::is_network_error(&e) => AppError::HomeserverUnreachable {
            url: homeserver.to_owned(),
            source: Box::new(e),
        },
        _ => match e {
            matrix_sdk::Error::StateStore(_) => AppError::LocalState(Box::new(e)),
            _ => AppError::Leave {
                room,
                source: Box::new(e),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_falls_back_to_room_id() {
        assert_eq!(display_name_or_id(RoomDisplayName::Empty, "!r:x"), "!r:x");
        assert_eq!(
            display_name_or_id(RoomDisplayName::Named("  ".to_owned()), "!r:x"),
            "!r:x"
        );
        assert_eq!(
            display_name_or_id(RoomDisplayName::Named("Lobby".to_owned()), "!r:x"),
            "Lobby"
        );
        assert_eq!(
            display_name_or_id(RoomDisplayName::EmptyWas("Bob".to_owned()), "!r:x"),
            "Bob"
        );
    }

    #[test]
    fn unknown_encryption_is_not_treated_as_unencrypted() {
        assert_eq!(
            encryption(&EncryptionState::Unknown),
            RoomEncryptionState::Unknown
        );
        assert_eq!(
            encryption(&EncryptionState::NotEncrypted),
            RoomEncryptionState::NotEncrypted
        );
        assert_eq!(
            encryption(&EncryptionState::Encrypted),
            RoomEncryptionState::Encrypted
        );
    }

    #[test]
    fn maps_membership() {
        assert_eq!(membership(RoomState::Joined), RoomMembership::Joined);
        assert_eq!(membership(RoomState::Invited), RoomMembership::Invited);
        assert_eq!(membership(RoomState::Left), RoomMembership::Left);
        assert_eq!(membership(RoomState::Banned), RoomMembership::Banned);
        assert_eq!(membership(RoomState::Knocked), RoomMembership::Knocked);
    }

    #[test]
    fn parses_room_ids_and_aliases() {
        assert!(parse_room_id("!abc:matrix.localhost").is_ok());
        assert!(parse_room_or_alias("!abc:matrix.localhost").is_ok());
        assert!(parse_room_or_alias("#rust-playground:matrix.localhost").is_ok());
        for bad in ["", "abc", "#nocolon", "@alice:matrix.localhost"] {
            assert!(
                matches!(
                    parse_room_or_alias(bad),
                    Err(AppError::InvalidRoomId { .. })
                ),
                "accepted {bad:?}"
            );
        }
        assert!(parse_room_id("#alias:matrix.localhost").is_err());

        // Room version 12 IDs have no server part; both forms are kept as is.
        for id in [
            "!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg",
            "!opaque_id:matrix.localhost",
        ] {
            assert_eq!(parse_room_id(id).unwrap().as_str(), id);
        }
    }
}
