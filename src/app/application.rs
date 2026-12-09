//! Application-level orchestration: ties a profile's saved session, the
//! restored SDK client and the sync checkpoint together. The CLI talks to
//! this type only through application models and events.

use std::cell::RefCell;
use std::collections::BTreeMap;

use matrix_sdk::Client;
use matrix_sdk::ruma::{OwnedRoomId, OwnedServerName, RoomId, RoomOrAliasId, UserId};

use super::events::{AppEvent, ConnectionState, diff_rooms};
use super::models::{
    LeaveOutcome, LeavePlan, LeaveRoomResult, PredecessorLeaveOutcome, RoomCounts, RoomFilter,
    RoomMembership, RoomSummary, SyncSummary,
};
use super::models::{MessageBody, MessageLimit, MessagePage, MessagePaginationToken, SentMessage};
use crate::commands::load_profile_session;
use crate::config::{ProfileLock, ProfilePaths};
use crate::domain::{ProfileName, SyncMode, SyncToken};
use crate::error::{AppError, Result};
use crate::matrix::messages::{self, DeliveryTracker, MessageReceiver};
use crate::matrix::synchronization::{self, SyncContext};
use crate::matrix::{MatrixClientFactory, PersistedClientSession, RetryPolicy, rooms};

/// Whether the command changes profile state (sync checkpoint, membership).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reads local state only. No lock is taken.
    ReadOnly,
    /// Takes the profile lock, so only one such process runs per profile.
    Exclusive,
    /// Exclusive, for a long-running sync: the SDK retries failed requests
    /// with backoff for a few minutes instead of failing fast.
    LongRunning,
}

pub struct Application {
    profile: ProfilePaths,
    session: PersistedClientSession,
    client: Client,
    _lock: Option<ProfileLock>,
}

/// Where `sync_once` starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStart {
    /// From the saved checkpoint, or from scratch if there is none.
    Checkpoint,
    /// From scratch, ignoring any saved checkpoint.
    Initial,
}

/// Whether `leave_plan` accepts a room whose predecessors would also be
/// left (the SDK always leaves the whole upgrade chain).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Predecessors {
    Refuse,
    Include,
}

/// Result of `join`.
pub struct JoinOutcome {
    pub room: RoomSummary,
    /// Set if the follow-up sync failed; the join itself succeeded.
    pub sync_error: Option<AppError>,
}

impl Application {
    /// Loads the profile's session and restores the SDK client from its
    /// persistent store.
    pub async fn open(profile: &ProfilePaths, access: Access) -> Result<Self> {
        let session = load_profile_session(profile)?;
        let lock = match access {
            Access::Exclusive | Access::LongRunning => Some(ProfileLock::acquire(profile)?),
            Access::ReadOnly => None,
        };
        let retry = match access {
            Access::LongRunning => RetryPolicy::Persistent,
            Access::ReadOnly | Access::Exclusive => RetryPolicy::Short,
        };
        let client = MatrixClientFactory::restore_with(&session, retry).await?;
        Ok(Self {
            profile: profile.clone(),
            session,
            client,
            _lock: lock,
        })
    }

    pub fn profile_name(&self) -> &ProfileName {
        &self.profile.name
    }

    pub fn user_id(&self) -> &UserId {
        &self.session.matrix_session.meta.user_id
    }

    /// True once at least one sync has completed and been checkpointed.
    pub fn has_synced(&self) -> bool {
        self.session.sync_token.is_some()
    }

    fn sync_context(&self) -> SyncContext<'_> {
        SyncContext {
            profile: &self.profile.name,
        }
    }

    /// Runs one sync from the saved checkpoint (or an initial sync if there
    /// is none, or if `start` is `Initial`) and saves the new checkpoint.
    pub async fn sync_once(&mut self, start: SyncStart) -> Result<SyncSummary> {
        let token = match start {
            SyncStart::Initial => None,
            SyncStart::Checkpoint => self
                .session
                .checked_sync_token(&self.profile.session_file)?,
        };
        let mode = SyncMode::of(token.as_ref());
        tracing::info!(
            profile = %self.profile.name,
            user_id = %self.session.matrix_session.meta.user_id,
            %mode,
            "synchronization started"
        );

        let response = synchronization::sync_once(&self.client, token, &self.sync_context())
            .await
            // The error is returned to the caller, which reports it.
            .inspect_err(|e| tracing::info!(error = %e, "synchronization failed"))?;
        let rooms_in_response = synchronization::response_room_counts(&response);
        tracing::info!(
            rooms_updated = rooms_in_response.total(),
            "synchronization completed"
        );

        self.save_checkpoint(synchronization::next_batch(&response))?;

        let local_rooms = RoomCounts::of(&rooms::list(&self.client, RoomFilter::All).await);
        Ok(SyncSummary {
            mode,
            rooms_in_response,
            local_rooms,
        })
    }

    fn save_checkpoint(&mut self, token: SyncToken) -> Result<()> {
        match self
            .session
            .save_sync_token(&self.profile.session_file, token)
        {
            Ok(()) => {
                tracing::debug!(profile = %self.profile.name, "sync checkpoint saved");
                Ok(())
            }
            Err(e) => {
                tracing::error!(profile = %self.profile.name, error = %e, "sync checkpoint could not be saved");
                Err(e)
            }
        }
    }

    /// Syncs continuously until `shutdown` resolves or syncing fails.
    ///
    /// Each processed response is checkpointed before the next request.
    /// Room list changes are reported through `on_event`; responses that
    /// change no room produce no events.
    ///
    /// Cancellation: on shutdown the SDK's sync future is dropped, which
    /// cancels the in-flight long-poll request. Checkpoints are written
    /// synchronously, so a shutdown never interrupts a write halfway.
    pub async fn watch<S, E>(&mut self, shutdown: S, on_event: E) -> Result<()>
    where
        S: Future<Output = Result<()>>,
        E: FnMut(AppEvent),
    {
        self.run_watch(shutdown, on_event, None).await
    }

    /// Like [`watch`](Self::watch), and also delivers new messages of one
    /// joined room as [`AppEvent::MessageReceived`], in the order the SDK
    /// processed them. Uses the same sync loop; nothing else syncs.
    ///
    /// Requires a saved checkpoint: an initial sync returns a snapshot of
    /// recent history, which must not be reported as newly received.
    ///
    /// Message event handlers are registered before the first request and
    /// feed a bounded channel. A sync checkpoint is saved only after every
    /// message of its response has been passed to `on_event`, so a crash or
    /// Ctrl+C never skips a message (it may repeat one: delivery is at least
    /// once, identified by event ID).
    pub async fn watch_messages<S, E>(
        &mut self,
        room_id: &RoomId,
        shutdown: S,
        on_event: E,
    ) -> Result<()>
    where
        S: Future<Output = Result<()>>,
        E: FnMut(AppEvent),
    {
        if self
            .session
            .checked_sync_token(&self.profile.session_file)?
            .is_none()
        {
            return Err(AppError::NoSyncCheckpoint {
                profile: self.profile.name.clone(),
            });
        }
        let (receiver, tracker) = messages::subscribe(&self.client, room_id, &self.profile.name)?;
        let stream = MessageStream {
            room_id: room_id.to_owned(),
            receiver,
            tracker,
        };
        let result = self.run_watch(shutdown, on_event, Some(stream)).await;
        tracing::info!(room_id = %room_id, "message event handlers removed");
        result
    }

    async fn run_watch<S, E>(
        &mut self,
        shutdown: S,
        on_event: E,
        messages: Option<MessageStream>,
    ) -> Result<()>
    where
        S: Future<Output = Result<()>>,
        E: FnMut(AppEvent),
    {
        let on_event = RefCell::new(on_event);
        let emit = |event: AppEvent| (on_event.borrow_mut())(event);
        let (watched_room, mut receiver, tracker) = match messages {
            Some(m) => (Some(m.room_id), Some(m.receiver), Some(m.tracker)),
            None => (None, None, None),
        };

        let token = self
            .session
            .checked_sync_token(&self.profile.session_file)?;
        let mode = SyncMode::of(token.as_ref());
        tracing::info!(
            profile = %self.profile.name,
            user_id = %self.session.matrix_session.meta.user_id,
            %mode,
            "synchronization started"
        );
        emit(AppEvent::SyncStarted { mode });
        emit(AppEvent::ConnectionStateChanged(
            ConnectionState::Connecting,
        ));

        let rooms = rooms::snapshot(&self.client).await;
        // Borrow the fields separately: the response handler updates the
        // session in place while the client and profile are shared.
        let Self {
            profile,
            session,
            client,
            ..
        } = self;
        let state = RefCell::new(WatchState {
            session,
            rooms,
            connection: ConnectionState::Connecting,
        });

        let outcome = {
            let client = &*client;
            let state = &state;
            let emit = &emit;
            let session_file = &profile.session_file;
            let profile_name = &profile.name;
            let tracker = tracker.as_ref();
            let watched_room = watched_room.as_deref();

            let on_response = move |response: matrix_sdk::sync::SyncResponse| async move {
                // The SDK has run the event handlers for this response.
                // Hold the checkpoint until their messages are handled.
                if let Some(tracker) = tracker {
                    if let Some(e) = tracker.failure() {
                        return Err(e);
                    }
                    tracker.wait_until_processed().await?;
                }
                let gap = watched_room.is_some_and(|id| {
                    response
                        .rooms
                        .joined
                        .get(id)
                        .is_some_and(|update| update.timeline.limited)
                });
                let changed = !response.rooms.is_empty();
                tracing::debug!(
                    rooms_updated = response.rooms.iter_all_room_ids().count(),
                    "synchronization completed"
                );
                let new_rooms = if changed {
                    Some(rooms::snapshot(client).await)
                } else {
                    None
                };

                // No await below this point: the checkpoint write cannot be
                // interrupted by cancellation.
                let mut st = state.borrow_mut();
                if let Err(e) = st
                    .session
                    .save_sync_token(session_file, synchronization::next_batch(&response))
                {
                    tracing::error!(profile = %profile_name, error = %e, "sync checkpoint could not be saved");
                    return Err(e);
                }
                tracing::debug!(profile = %profile_name, "sync checkpoint saved");

                if st.connection != ConnectionState::Connected {
                    st.connection = ConnectionState::Connected;
                    emit(AppEvent::ConnectionStateChanged(ConnectionState::Connected));
                }
                if gap && let Some(id) = watched_room {
                    tracing::info!(room_id = %id, "timeline gap: the server left out older events");
                    emit(AppEvent::TimelineGap(id.to_owned()));
                }
                if let Some(new_rooms) = new_rooms {
                    let events = diff_rooms(&st.rooms, &new_rooms);
                    if new_rooms.len() != st.rooms.len() {
                        tracing::info!(
                            previous = st.rooms.len(),
                            current = new_rooms.len(),
                            "room count changed"
                        );
                    }
                    st.rooms = new_rooms;
                    for event in events {
                        log_room_event(&event);
                        emit(event);
                    }
                }
                Ok(())
            };

            // Hands queued messages to `on_event`. Runs alongside the sync
            // loop, in the same task, so a full channel drains while the
            // event handler waits.
            let consume = async {
                let Some(receiver) = receiver.as_mut() else {
                    return std::future::pending().await;
                };
                while let Some(message) = receiver.recv().await {
                    emit(AppEvent::MessageReceived(message));
                    receiver.mark_processed();
                }
                Err(AppError::MessageDelivery(
                    "the message event handler stopped",
                ))
            };

            let ctx = SyncContext {
                profile: profile_name,
            };
            tokio::select! {
                result = synchronization::run_loop(client, token, &ctx, on_response) => {
                    match result {
                        // The loop only ends on its own through an error.
                        Ok(()) => Ok(false),
                        Err(e) => Err(e),
                    }
                }
                result = consume => result,
                result = shutdown => result.map(|()| true),
            }
        };
        drop(state);

        // Messages already queued when shutdown arrived were received from
        // the server; show them rather than drop them. Their checkpoint was
        // not saved, so they will be delivered again next time.
        if let (Ok(true), Some(receiver)) = (&outcome, receiver.as_mut()) {
            while let Some(message) = receiver.try_recv() {
                emit(AppEvent::MessageReceived(message));
                receiver.mark_processed();
            }
        }
        drop(tracker);

        match outcome {
            Ok(_) => {
                tracing::info!(profile = %profile.name, "synchronization stopped");
                emit(AppEvent::SyncStopped);
                Ok(())
            }
            Err(e) => {
                tracing::warn!(profile = %profile.name, error = %e, "synchronization failed");
                emit(AppEvent::ConnectionStateChanged(
                    ConnectionState::Disconnected,
                ));
                Err(e)
            }
        }
    }

    /// One page of a joined room's history, oldest message first, going
    /// back from `from` (or from the newest event).
    pub async fn message_history(
        &self,
        room_id: &RoomId,
        limit: MessageLimit,
        from: Option<&MessagePaginationToken>,
    ) -> Result<MessagePage> {
        tracing::info!(profile = %self.profile.name, room_id = %room_id, "message history requested");
        messages::history(&self.client, room_id, &self.profile.name, limit, from).await
    }

    /// Sends a plain-text message to a joined room, once. Success means the
    /// homeserver accepted the event, nothing more.
    pub async fn send_text_message(
        &self,
        room_id: &RoomId,
        body: MessageBody,
    ) -> Result<SentMessage> {
        tracing::info!(profile = %self.profile.name, room_id = %room_id, "message send requested");
        messages::send_text(&self.client, room_id, &self.profile.name, body).await
    }

    /// Rooms from the SDK's local state.
    pub async fn rooms(&self, filter: RoomFilter) -> Vec<RoomSummary> {
        rooms::list(&self.client, filter).await
    }

    /// One room from the SDK's local state. For a joined room whose
    /// encryption state is unknown locally, the SDK asks the homeserver.
    pub async fn room(&self, room_id: &RoomId) -> Result<RoomSummary> {
        rooms::get_with_encryption(&self.client, room_id)
            .await
            .ok_or_else(|| self.room_not_known(room_id))
    }

    fn room_not_known(&self, room_id: &RoomId) -> AppError {
        AppError::RoomNotKnown {
            room: room_id.to_owned(),
            profile: self.profile.name.clone(),
        }
    }

    /// Joins a room by ID or alias (also accepts an invitation), then runs
    /// one sync so the local state reflects the new membership.
    pub async fn join(
        &mut self,
        target: &RoomOrAliasId,
        via: &[OwnedServerName],
    ) -> Result<JoinOutcome> {
        let room_id = rooms::join(&self.client, target, via).await?;

        let sync_error = match self.sync_once(SyncStart::Checkpoint).await {
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "sync after join failed; local state may be stale");
                Some(e)
            }
        };
        let room = rooms::get(&self.client, &room_id)
            .await
            .ok_or_else(|| self.room_not_known(&room_id))?;
        Ok(JoinOutcome { room, sync_error })
    }

    /// Checks, from local state only, that `room_id` can be left, and works
    /// out which other rooms the SDK's leave operation would also leave.
    ///
    /// Refuses (without contacting the homeserver) a room that is unknown,
    /// already left, banned or knocked, and a room whose predecessors would
    /// also be left unless `predecessors` is `Include`.
    pub async fn leave_plan(
        &self,
        room_id: &RoomId,
        predecessors: Predecessors,
    ) -> Result<LeavePlan> {
        let plan = rooms::leave_plan(&self.client, room_id)
            .await?
            .ok_or_else(|| self.room_not_known(room_id))?;
        tracing::info!(
            profile = %self.profile.name,
            room_id = %plan.room_id,
            previous = %plan.previous,
            predecessors = plan.predecessors.len(),
            "leave requested"
        );
        let unsupported = |reason| AppError::LeaveUnsupported {
            room: plan.room_id.clone(),
            membership: plan.previous,
            reason,
        };
        match plan.previous {
            RoomMembership::Joined | RoomMembership::Invited => {}
            RoomMembership::Left => {
                return Err(AppError::RoomAlreadyLeft {
                    room: plan.room_id.clone(),
                });
            }
            RoomMembership::Banned => {
                return Err(unsupported(
                    "A banned user is not in the room, so there is nothing to leave; only a room moderator can lift the ban.",
                ));
            }
            RoomMembership::Knocked => {
                return Err(unsupported(
                    "Withdrawing a knock is not supported; only joined rooms and invitations can be left.",
                ));
            }
        }

        let affected: Vec<_> = plan.affected_predecessors().collect();
        if !affected.is_empty() && predecessors == Predecessors::Refuse {
            let rooms = affected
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
                .join("\n");
            return Err(AppError::PredecessorsWouldBeLeft {
                room: plan.room_id.clone(),
                rooms,
            });
        }
        Ok(plan)
    }

    /// Leaves a joined room or rejects an invitation through the SDK, then
    /// runs one sync and reads the resulting local state.
    ///
    /// Returns `Err` only if the leave operation failed. A failed follow-up
    /// sync is reported in `LeaveOutcome::sync_error`.
    pub async fn leave(&mut self, plan: &LeavePlan) -> Result<LeaveOutcome> {
        let id = &plan.room_id;
        let result = LeaveRoomResult::for_membership(plan.previous);

        rooms::leave(&self.client, id).await?;
        if result == LeaveRoomResult::InvitationRejected {
            tracing::info!(room_id = %id, "invitation rejected");
        }
        let retained_before_sync = self.local_membership(id).await.is_some();
        tracing::debug!(
            room_id = %id,
            retained = retained_before_sync,
            "local state after the leave operation, before syncing"
        );

        let sync_error = match self.sync_once(SyncStart::Checkpoint).await {
            Ok(_) => {
                tracing::info!(room_id = %id, "synchronization after leave succeeded");
                None
            }
            Err(e) => {
                tracing::warn!(error = %e, "synchronization after leave failed; local state may be stale");
                Some(e)
            }
        };

        let local_membership = self.local_membership(id).await;
        tracing::info!(
            room_id = %id,
            membership = local_membership.as_ref().map_or("not retained".to_owned(), ToString::to_string),
            "final local membership"
        );
        // `Room::leave` marks the room left locally as soon as the server
        // answers; only a sync can bring the old membership back.
        if let Some(m) = local_membership
            && m == plan.previous
        {
            return Err(AppError::LeaveNotConfirmed {
                room: id.clone(),
                membership: m,
            });
        }

        let mut predecessors = Vec::new();
        for p in plan.affected_predecessors() {
            let outcome = PredecessorLeaveOutcome {
                room_id: p.room_id.clone(),
                previous: p.membership,
                local_membership: self.local_membership(&p.room_id).await,
            };
            tracing::info!(
                room_id = %outcome.room_id,
                previous = %outcome.previous,
                left = outcome.succeeded(),
                "predecessor room processed"
            );
            predecessors.push(outcome);
        }

        Ok(LeaveOutcome {
            room_id: id.clone(),
            previous: plan.previous,
            result,
            local_membership,
            forgotten_before_sync: !retained_before_sync,
            predecessors,
            sync_error,
        })
    }

    async fn local_membership(&self, room_id: &RoomId) -> Option<RoomMembership> {
        rooms::get(&self.client, room_id)
            .await
            .map(|r| r.membership)
    }
}

/// The live message stream of the room being watched.
struct MessageStream {
    room_id: OwnedRoomId,
    receiver: MessageReceiver,
    tracker: DeliveryTracker,
}

struct WatchState<'a> {
    /// The application's session, updated in place with each checkpoint.
    session: &'a mut PersistedClientSession,
    rooms: BTreeMap<OwnedRoomId, RoomSummary>,
    connection: ConnectionState,
}

fn log_room_event(event: &AppEvent) {
    match event {
        AppEvent::RoomAdded(room) if room.membership == RoomMembership::Invited => {
            tracing::info!(room_id = %room.room_id, "room invitation received");
        }
        AppEvent::RoomAdded(room) => {
            tracing::info!(room_id = %room.room_id, membership = %room.membership, "room added");
        }
        AppEvent::RoomUpdated { previous, current }
            if previous.membership != current.membership =>
        {
            match current.membership {
                RoomMembership::Joined => tracing::info!(room_id = %current.room_id, "room joined"),
                RoomMembership::Invited => {
                    tracing::info!(room_id = %current.room_id, "room invitation received")
                }
                _ => tracing::info!(
                    room_id = %current.room_id,
                    membership = %current.membership,
                    "room membership changed"
                ),
            }
        }
        AppEvent::RoomUpdated { current, .. } => {
            tracing::debug!(room_id = %current.room_id, "room metadata changed");
        }
        AppEvent::RoomRemoved(room_id) => tracing::info!(room_id = %room_id, "room removed"),
        _ => {}
    }
}
