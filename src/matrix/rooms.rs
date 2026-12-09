//! Room discovery and joining through the Matrix SDK.
//!
//! Everything here reads the SDK's local state (filled by sync) except
//! `join` and `leave`, which call the homeserver through the SDK.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::{OwnedRoomId, OwnedServerName, RoomId, RoomOrAliasId};
use matrix_sdk::{Client, Room, RoomState};

use crate::domain::{
    EncryptionState, LeavePlan, PredecessorRoom, RoomDisplayName, RoomFilter, RoomMembership,
    RoomSummary,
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
    out.sort_by_cached_key(|r| (r.display_name.as_str().to_lowercase(), r.room_id.clone()));
    out
}

/// All known rooms keyed by room ID, for change detection.
pub async fn snapshot(client: &Client) -> BTreeMap<OwnedRoomId, RoomSummary> {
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
    if summary.encryption == EncryptionState::Unknown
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
    let room_id = room.room_id();
    // `display_name` returns the SDK's cached name, computing it from room
    // state and heroes if needed.
    let display_name = match room.display_name().await {
        Ok(name) => display_name(name, room_id),
        Err(e) => {
            tracing::warn!(room_id = %room_id, error = %e, "could not compute room display name");
            RoomDisplayName::fallback(room_id)
        }
    };
    RoomSummary {
        room_id: room_id.to_owned(),
        display_name,
        membership: membership(room.state()),
        encryption: encryption(&room.encryption_state()),
    }
}

fn display_name(name: matrix_sdk::RoomDisplayName, room_id: &RoomId) -> RoomDisplayName {
    use matrix_sdk::RoomDisplayName as Sdk;
    match name {
        Sdk::Named(s) | Sdk::Aliased(s) | Sdk::Calculated(s) | Sdk::EmptyWas(s) => {
            RoomDisplayName::new(s, room_id)
        }
        Sdk::Empty => RoomDisplayName::fallback(room_id),
    }
}

/// The SDK's room state as the application's membership.
pub(crate) fn membership(state: RoomState) -> RoomMembership {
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

fn encryption(state: &matrix_sdk::EncryptionState) -> EncryptionState {
    // `is_encrypted` also covers the SDK's optional state-encryption variant.
    if state.is_encrypted() {
        EncryptionState::Encrypted
    } else if matches!(state, matrix_sdk::EncryptionState::NotEncrypted) {
        EncryptionState::NotEncrypted
    } else {
        EncryptionState::Unknown
    }
}

/// Joins a room by ID or alias (this also accepts a pending invitation) and
/// returns the joined room's ID.
pub async fn join(
    client: &Client,
    target: &RoomOrAliasId,
    via: &[OwnedServerName],
) -> Result<OwnedRoomId> {
    tracing::info!(room = %target, "joining room");
    let started = Instant::now();
    let room = client
        .join_room_by_id_or_alias(target, via)
        .await
        .map_err(|e| map_join_error(e, target, client.homeserver()))?;
    tracing::info!(
        room_id = %room.room_id(),
        duration_ms = started.elapsed().as_millis(),
        "room joined"
    );
    Ok(room.room_id().to_owned())
}

fn map_join_error(e: matrix_sdk::Error, target: &RoomOrAliasId, homeserver: url::Url) -> AppError {
    let room = target.to_owned();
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
            url: homeserver,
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
                room: room_id.to_owned(),
                cycle_at: predecessor.room_id,
            });
        }
        let Some(previous) = client.get_room(&predecessor.room_id) else {
            unknown_predecessor = Some(predecessor.room_id);
            break;
        };
        predecessors.push(PredecessorRoom {
            room_id: previous.room_id().to_owned(),
            membership: membership(previous.state()),
            confirmed_by_tombstone: previous
                .successor_room()
                .is_some_and(|s| s.room_id == current.room_id()),
        });
        current = previous;
    }
    Ok(Some(LeavePlan {
        room_id: room_id.to_owned(),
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
        room: room_id.to_owned(),
        source: "the room disappeared from local state".into(),
    })?;
    let state = room.state();
    if !matches!(state, RoomState::Joined | RoomState::Invited) {
        return Err(AppError::LeaveUnsupported {
            room: room_id.to_owned(),
            membership: membership(state),
            reason: "Only joined rooms and invitations can be left.",
        });
    }
    tracing::info!(room_id = %room_id, "leave operation started");
    let started = Instant::now();
    match room.leave().await {
        Ok(()) => {
            tracing::info!(
                room_id = %room_id,
                duration_ms = started.elapsed().as_millis(),
                "leave operation succeeded"
            );
            Ok(())
        }
        Err(e) => {
            tracing::warn!(
                room_id = %room_id,
                duration_ms = started.elapsed().as_millis(),
                error = %e,
                "leave operation failed"
            );
            Err(map_leave_error(e, room_id, client.homeserver()))
        }
    }
}

fn map_leave_error(e: matrix_sdk::Error, room_id: &RoomId, homeserver: url::Url) -> AppError {
    let room = room_id.to_owned();
    match e.client_api_error_kind() {
        Some(ErrorKind::UnknownToken { .. }) => AppError::SessionRejected(Box::new(e)),
        Some(ErrorKind::LimitExceeded(_)) => AppError::RateLimited(Box::new(e)),
        _ if super::synchronization::is_network_error(&e) => AppError::HomeserverUnreachable {
            url: homeserver,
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
    use crate::matrix::test_support::{api_error, offline_client};
    use matrix_sdk::RoomDisplayName as Sdk;
    use matrix_sdk::ruma::room_id;

    #[test]
    fn display_name_falls_back_to_room_id() {
        let id = room_id!("!r:x");
        let name = |n| display_name(n, id).as_str().to_owned();
        assert_eq!(name(Sdk::Empty), "!r:x");
        assert_eq!(name(Sdk::Named("  ".to_owned())), "!r:x");
        assert_eq!(name(Sdk::Named("Lobby".to_owned())), "Lobby");
        assert_eq!(name(Sdk::EmptyWas("Bob".to_owned())), "Bob");
        let v12 = room_id!("!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg");
        assert_eq!(display_name(Sdk::Empty, v12).as_str(), v12.as_str());
    }

    #[test]
    fn unknown_encryption_is_not_treated_as_unencrypted() {
        use matrix_sdk::EncryptionState as Sdk;
        assert_eq!(encryption(&Sdk::Unknown), EncryptionState::Unknown);
        assert_eq!(
            encryption(&Sdk::NotEncrypted),
            EncryptionState::NotEncrypted
        );
        assert_eq!(encryption(&Sdk::Encrypted), EncryptionState::Encrypted);
    }

    #[test]
    fn maps_membership() {
        assert_eq!(membership(RoomState::Joined), RoomMembership::Joined);
        assert_eq!(membership(RoomState::Invited), RoomMembership::Invited);
        assert_eq!(membership(RoomState::Left), RoomMembership::Left);
        assert_eq!(membership(RoomState::Banned), RoomMembership::Banned);
        assert_eq!(membership(RoomState::Knocked), RoomMembership::Knocked);
    }

    #[tokio::test]
    async fn join_errors_are_classified() {
        let client = offline_client().await;
        let target = <&RoomOrAliasId>::try_from("#lobby:matrix.localhost").unwrap();
        let map = |status, code, msg| {
            map_join_error(api_error(status, code, msg), target, client.homeserver())
        };
        assert!(matches!(
            map(404, "M_NOT_FOUND", "Room alias not found"),
            AppError::RoomNotFound { room, .. } if room == target
        ));
        match map(403, "M_FORBIDDEN", "You are not invited to this room.") {
            AppError::JoinRejected { reason, .. } => {
                assert!(reason.contains("not invited"), "{reason}")
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            map(401, "M_UNKNOWN_TOKEN", "Invalid access token"),
            AppError::SessionRejected(_)
        ));
        assert!(matches!(
            map(500, "M_UNKNOWN", "Internal server error"),
            AppError::Join { .. }
        ));
    }

    #[tokio::test]
    async fn leave_errors_are_classified() {
        let client = offline_client().await;
        let id = room_id!("!r:matrix.localhost");
        let map =
            |status, code| map_leave_error(api_error(status, code, "x"), id, client.homeserver());
        assert!(matches!(
            map(429, "M_LIMIT_EXCEEDED"),
            AppError::RateLimited(_)
        ));
        assert!(matches!(
            map(401, "M_UNKNOWN_TOKEN"),
            AppError::SessionRejected(_)
        ));
        assert!(matches!(
            map(500, "M_UNKNOWN"),
            AppError::Leave { room, .. } if room == id
        ));
    }

    const IDS: [&str; 2] = [
        "!opaque_id:matrix.localhost",
        "!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg",
    ];

    #[tokio::test]
    async fn room_lookup_accepts_legacy_and_v12_ids() {
        let client = offline_client().await;
        for raw in IDS {
            let id = RoomId::parse(raw).unwrap();
            assert!(get(&client, &id).await.is_none());
            assert!(get_with_encryption(&client, &id).await.is_none());
            assert!(leave_plan(&client, &id).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn leave_reports_the_typed_room_id_unchanged() {
        let client = offline_client().await;
        for raw in IDS {
            let id = RoomId::parse(raw).unwrap();
            match leave(&client, &id).await {
                Err(AppError::Leave { room, .. }) => assert_eq!(room, id),
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}
