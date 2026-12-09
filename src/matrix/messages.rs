//! Room messages through the Matrix SDK: history (`Room::messages`),
//! sending (`Room::send`) and live delivery (room event handlers).
//!
//! Encryption is entirely the SDK's: it encrypts outgoing events in
//! encrypted rooms and decrypts incoming ones where it has the keys. This
//! module only reads what the SDK reports about each event.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use matrix_sdk::config::RequestConfig;
use matrix_sdk::deserialized_responses::{EncryptionInfo, TimelineEvent, TimelineEventKind};
use matrix_sdk::event_handler::EventHandlerDropGuard;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::client::filter::RoomEventFilter;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::encrypted::{
    OriginalSyncRoomEncryptedEvent, SyncRoomEncryptedEvent,
};
use matrix_sdk::ruma::events::room::message::{
    MessageType, OriginalSyncRoomMessageEvent, RoomMessageEventContent, SyncRoomMessageEvent,
};
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
use matrix_sdk::ruma::{RoomId, TransactionId, UInt};
use matrix_sdk::{Client, Room, RoomState};
use tokio::sync::{mpsc, watch};

use super::rooms::membership;
use super::synchronization::is_network_error;
use crate::domain::{
    ChatMessage, MessageBody, MessageEncryptionState, MessageKind, MessageLimit, MessagePage,
    MessagePaginationToken, MessageTimestamp, ProfileName, SendStatus, SentMessage,
};
use crate::error::{AppError, Result};

/// Timeout for the send request itself. Retries are disabled for it.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// Capacity of the live message channel. When it is full the event handler
/// waits, which holds up the SDK's sync processing (backpressure) instead
/// of dropping messages.
pub const MESSAGE_CHANNEL_CAPACITY: usize = 64;

/// Event types requested from `/messages`. `m.room.encrypted` is needed for
/// encrypted rooms: the server cannot see what is inside, so these may turn
/// out to be other event types (reactions, edits) after decryption, which
/// are then skipped.
const HISTORY_EVENT_TYPES: [&str; 2] = ["m.room.message", "m.room.encrypted"];

/// The room, if it is known locally and joined.
fn joined_room(client: &Client, room_id: &RoomId, profile: &ProfileName) -> Result<Room> {
    let room = client
        .get_room(room_id)
        .ok_or_else(|| AppError::RoomNotKnown {
            room: room_id.to_owned(),
            profile: profile.clone(),
        })?;
    match room.state() {
        RoomState::Joined => Ok(room),
        state => Err(AppError::RoomNotJoined {
            room: room_id.to_owned(),
            membership: membership(state),
        }),
    }
}

// ---------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------

/// Fetches one page of history, going backwards from `from` (or from the
/// newest event), and returns it oldest first.
///
/// One undecryptable or malformed event never fails the page: it becomes
/// an undecryptable placeholder or is counted in `skipped_events`. Nothing
/// is stored: the SDK does not cache `/messages` results here.
pub async fn history(
    client: &Client,
    room_id: &RoomId,
    profile: &ProfileName,
    limit: MessageLimit,
    from: Option<&MessagePaginationToken>,
) -> Result<MessagePage> {
    let room = joined_room(client, room_id, profile)?;

    let mut filter = RoomEventFilter::default();
    filter.types = Some(
        HISTORY_EVENT_TYPES
            .iter()
            .map(|t| (*t).to_owned())
            .collect(),
    );
    let mut options = MessagesOptions::backward().from(from.map(MessagePaginationToken::as_str));
    options.limit = UInt::from(limit.get());
    options.filter = filter;

    tracing::info!(room_id = %room_id, limit = limit.get(), continued = from.is_some(), "history request started");
    let started = Instant::now();
    let response = room
        .messages(options)
        .await
        .map_err(|e| map_history_error(e, room_id, from.is_some(), client))?;

    let returned = response.chunk.len();
    let page = page_from_response(room_id, response.chunk, response.end);
    tracing::info!(
        room_id = %room_id,
        events = returned,
        messages = page.messages.len(),
        skipped = page.skipped_events,
        more = page.next_page.is_some(),
        duration_ms = started.elapsed().as_millis(),
        "history request completed"
    );
    Ok(page)
}

/// Builds a page from a backward `/messages` chunk (newest first).
///
/// The server's order is kept and only reversed, never sorted by timestamp.
/// The `end` token continues to older events; it is dropped when the chunk
/// is empty, since the spec then says there is nothing more.
fn page_from_response(
    room_id: &RoomId,
    chunk: Vec<TimelineEvent>,
    end: Option<String>,
) -> MessagePage {
    let more = !chunk.is_empty();
    let mut messages = Vec::with_capacity(chunk.len());
    let mut skipped_events = 0;
    for event in chunk.iter().rev() {
        match message_from_timeline_event(room_id, event) {
            Some(message) => messages.push(message),
            None => skipped_events += 1,
        }
    }
    MessagePage {
        messages,
        next_page: end
            .filter(|_| more)
            .map(MessagePaginationToken::from_response),
        skipped_events,
    }
}

/// Converts one event from `Room::messages`, or `None` if it is not a
/// message this client shows.
fn message_from_timeline_event(room_id: &RoomId, event: &TimelineEvent) -> Option<ChatMessage> {
    let parsed = match event.raw().deserialize() {
        Ok(parsed) => parsed,
        Err(e) => {
            // The raw JSON may be ciphertext or arbitrary content: log only
            // the event ID.
            tracing::warn!(event_id = ?event.event_id(), error = %e, "skipping malformed event");
            return None;
        }
    };
    let AnySyncTimelineEvent::MessageLike(event_like) = parsed else {
        return None;
    };
    match (&event.kind, event_like) {
        (
            TimelineEventKind::UnableToDecrypt { utd_info, .. },
            AnySyncMessageLikeEvent::RoomEncrypted(e),
        ) => {
            let original = e.as_original()?;
            tracing::debug!(event_id = %original.event_id, reason = ?utd_info.reason, "event could not be decrypted");
            Some(undecryptable(room_id, original))
        }
        (kind, AnySyncMessageLikeEvent::RoomMessage(e)) => {
            let encryption = match kind {
                TimelineEventKind::Decrypted(_) => MessageEncryptionState::Decrypted,
                TimelineEventKind::PlainText { .. } => MessageEncryptionState::Plaintext,
                // A decryption failure always carries the encrypted event,
                // so this does not happen; do not guess if it does.
                TimelineEventKind::UnableToDecrypt { .. } => MessageEncryptionState::Unknown,
            };
            // Redacted messages have no content to show.
            Some(from_room_message(room_id, e.as_original()?, encryption))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Conversion
// ---------------------------------------------------------------------------

fn from_room_message(
    room_id: &RoomId,
    event: &OriginalSyncRoomMessageEvent,
    encryption: MessageEncryptionState,
) -> ChatMessage {
    let (kind, body) = match &event.content.msgtype {
        MessageType::Text(c) => (MessageKind::Text, Some(c.body.clone())),
        MessageType::Notice(c) => (MessageKind::Notice, Some(c.body.clone())),
        MessageType::Emote(c) => (MessageKind::Emote, Some(c.body.clone())),
        _ => (MessageKind::Unsupported, None),
    };
    ChatMessage {
        event_id: event.event_id.clone(),
        room_id: room_id.to_owned(),
        sender: event.sender.clone(),
        timestamp: MessageTimestamp::new(event.origin_server_ts),
        kind,
        body: body.map(MessageBody::from_received),
        encryption,
    }
}

/// A placeholder for an event the SDK could not decrypt. The ciphertext is
/// not kept.
fn undecryptable(room_id: &RoomId, event: &OriginalSyncRoomEncryptedEvent) -> ChatMessage {
    ChatMessage {
        event_id: event.event_id.clone(),
        room_id: room_id.to_owned(),
        sender: event.sender.clone(),
        timestamp: MessageTimestamp::new(event.origin_server_ts),
        kind: MessageKind::Unsupported,
        body: None,
        encryption: MessageEncryptionState::Undecryptable,
    }
}

/// Encryption state of an `m.room.message` handed to an event handler.
///
/// The SDK dispatches by the type of the event after decryption and passes
/// its decryption info along. So an `m.room.message` with info was
/// decrypted, and one without was sent as a plain `m.room.message`: an event
/// it failed to decrypt is dispatched as `m.room.encrypted` instead.
fn live_encryption(info: Option<&EncryptionInfo>) -> MessageEncryptionState {
    match info {
        Some(_) => MessageEncryptionState::Decrypted,
        None => MessageEncryptionState::Plaintext,
    }
}

// ---------------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------------

/// Sends a plain-text `m.text` message and waits for the homeserver's
/// answer. The SDK encrypts it if the room is encrypted.
///
/// Sent once: the request is not retried, by the SDK or here. The
/// transaction ID is generated here so it can be logged; a retry with the
/// same ID would be deduplicated by the server, but no retry happens.
pub async fn send_text(
    client: &Client,
    room_id: &RoomId,
    profile: &ProfileName,
    body: MessageBody,
) -> Result<SentMessage> {
    let room = joined_room(client, room_id, profile)?;
    let sender = room.own_user_id().to_owned();
    let txn_id = TransactionId::new();
    let content = RoomMessageEventContent::text_plain(body.into_string());

    tracing::info!(room_id = %room_id, transaction_id = %txn_id, "message send started");
    let started = Instant::now();
    let result = room
        .send(content)
        .with_transaction_id(txn_id.clone())
        .with_request_config(RequestConfig::new().timeout(SEND_TIMEOUT).disable_retry())
        .await;

    match result {
        Ok(sent) => {
            let event_id = sent.response.event_id;
            tracing::info!(
                room_id = %room_id,
                transaction_id = %txn_id,
                event_id = %event_id,
                encrypted = sent.encryption_info.is_some(),
                duration_ms = started.elapsed().as_millis(),
                "message send completed"
            );
            Ok(SentMessage {
                room_id: room_id.to_owned(),
                event_id,
                sender,
                status: SendStatus::AcceptedByHomeserver,
            })
        }
        Err(e) => {
            let err = map_send_error(e, room_id, profile, client);
            // The error is returned to the caller, which reports it.
            tracing::info!(
                room_id = %room_id,
                transaction_id = %txn_id,
                duration_ms = started.elapsed().as_millis(),
                error = %err,
                "message send failed"
            );
            Err(err)
        }
    }
}

/// What a failed send means for the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendFailure {
    /// The homeserver answered with an error: it did not accept the event.
    Rejected,
    /// Failed before the event could reach the homeserver.
    NotSent(&'static str),
    /// The request may or may not have been processed.
    Uncertain,
}

/// Classifies a failed send. Only an answer from the homeserver, or a
/// failure that happened before a connection was made, is definite;
/// anything else (a timeout, a dropped connection, a gateway error) may have
/// happened after the server stored the event.
fn classify_send_error(e: &matrix_sdk::Error) -> SendFailure {
    if let matrix_sdk::Error::Http(http) = e
        && let matrix_sdk::HttpError::Reqwest(r) = &**http
    {
        return if r.is_connect() || r.is_builder() {
            SendFailure::NotSent("could not connect to the homeserver")
        } else {
            SendFailure::Uncertain
        };
    }
    if let Some(api) = e.as_client_api_error() {
        let status = api.status_code;
        // A server error or gateway timeout says nothing about whether the
        // event was stored before it happened.
        return if status.is_server_error() || status.as_u16() == 408 {
            SendFailure::Uncertain
        } else {
            SendFailure::Rejected
        };
    }
    match e {
        matrix_sdk::Error::StateStore(_)
        | matrix_sdk::Error::CryptoStoreError(_)
        | matrix_sdk::Error::OlmError(_)
        | matrix_sdk::Error::MegolmError(_)
        | matrix_sdk::Error::SerdeJson(_) => {
            SendFailure::NotSent("it could not be prepared locally (encryption or local store)")
        }
        _ => SendFailure::Uncertain,
    }
}

fn map_send_error(
    e: matrix_sdk::Error,
    room_id: &RoomId,
    profile: &ProfileName,
    client: &Client,
) -> AppError {
    let room = room_id.to_owned();
    if let Some(ErrorKind::UnknownToken { .. }) = e.client_api_error_kind() {
        return AppError::SessionRejected(Box::new(e));
    }
    match classify_send_error(&e) {
        SendFailure::Rejected => {
            let reason = match e.client_api_error_kind() {
                Some(ErrorKind::Forbidden) => {
                    format!("permission denied ({})", api_message(&e))
                }
                Some(ErrorKind::LimitExceeded(_)) => {
                    "rate limited; wait a little before sending again".to_owned()
                }
                _ => api_message(&e),
            };
            AppError::MessageRejected {
                room,
                reason,
                source: Box::new(e),
            }
        }
        SendFailure::NotSent(stage) if is_network_error(&e) => AppError::MessageNotSent {
            room,
            stage,
            source: Box::new(AppError::HomeserverUnreachable {
                url: client.homeserver(),
                source: Box::new(e),
            }),
        },
        SendFailure::NotSent(stage) => AppError::MessageNotSent {
            room,
            stage,
            source: Box::new(e),
        },
        SendFailure::Uncertain => AppError::MessageSendUncertain {
            room,
            profile: profile.clone(),
            source: Box::new(e),
        },
    }
}

/// The homeserver's own error text, e.g. `M_FORBIDDEN: User not in room`.
fn api_message(e: &matrix_sdk::Error) -> String {
    e.as_client_api_error()
        .map(|api| api.to_string())
        .unwrap_or_else(|| "no reason given".to_owned())
}

fn map_history_error(
    e: matrix_sdk::Error,
    room_id: &RoomId,
    used_token: bool,
    client: &Client,
) -> AppError {
    let room = room_id.to_owned();
    if is_network_error(&e) {
        return AppError::HomeserverUnreachable {
            url: client.homeserver(),
            source: Box::new(e),
        };
    }
    let status = e.as_client_api_error().map(|api| api.status_code.as_u16());
    match e.client_api_error_kind() {
        Some(ErrorKind::UnknownToken { .. }) => AppError::SessionRejected(Box::new(e)),
        Some(ErrorKind::Forbidden) => AppError::HistoryForbidden {
            room,
            reason: api_message(&e),
            source: Box::new(e),
        },
        Some(ErrorKind::LimitExceeded(_)) => AppError::RateLimited(Box::new(e)),
        // Synapse answers a malformed `from` with 400 M_INVALID_PARAM or
        // M_UNKNOWN.
        Some(ErrorKind::InvalidParam | ErrorKind::Unknown) if used_token && status == Some(400) => {
            AppError::InvalidPaginationToken(Box::new(e))
        }
        _ => AppError::History {
            room,
            source: Box::new(e),
        },
    }
}

// ---------------------------------------------------------------------------
// Live delivery
// ---------------------------------------------------------------------------

/// Receiving end of the live message stream of one room.
pub struct MessageReceiver {
    rx: mpsc::Receiver<ChatMessage>,
    processed: watch::Sender<u64>,
}

impl MessageReceiver {
    /// The next message, in the order the SDK processed them. `None` once
    /// the event handler is gone.
    pub async fn recv(&mut self) -> Option<ChatMessage> {
        self.rx.recv().await
    }

    /// A message already queued, without waiting.
    pub fn try_recv(&mut self) -> Option<ChatMessage> {
        self.rx.try_recv().ok()
    }

    /// Records that one received message has been fully handled.
    pub fn mark_processed(&self) {
        self.processed.send_modify(|n| *n += 1);
    }
}

/// The event handler's side, shared with the sync loop: how many messages
/// were queued, how many were handled, and whether delivery failed.
pub struct DeliveryTracker {
    queued: Arc<AtomicU64>,
    processed: watch::Receiver<u64>,
    failure: Arc<OnceLock<&'static str>>,
    _handlers: [EventHandlerDropGuard; 2],
}

impl DeliveryTracker {
    /// Waits until every message queued so far has been handled. Called
    /// before a sync checkpoint is saved, so the checkpoint never moves past
    /// a message that was not shown yet.
    pub async fn wait_until_processed(&self) -> Result<()> {
        let target = self.queued.load(Ordering::SeqCst);
        let mut processed = self.processed.clone();
        processed
            .wait_for(|n| *n >= target)
            .await
            .map(|_| ())
            .map_err(|_| AppError::MessageDelivery("the message consumer stopped"))
    }

    /// The first delivery failure, if any.
    pub fn failure(&self) -> Option<AppError> {
        self.failure.get().copied().map(AppError::MessageDelivery)
    }
}

#[derive(Clone)]
struct Delivery {
    tx: mpsc::Sender<ChatMessage>,
    queued: Arc<AtomicU64>,
    /// Set once, by the first failed delivery.
    failure: Arc<OnceLock<&'static str>>,
}

impl Delivery {
    /// Queues a message, waiting while the channel is full. A closed
    /// channel is recorded as a failure, which stops the sync loop: the
    /// message is not silently dropped.
    async fn deliver(&self, message: ChatMessage) {
        let event_id = message.event_id.clone();
        match self.tx.send(message).await {
            Ok(()) => {
                self.queued.fetch_add(1, Ordering::SeqCst);
                tracing::debug!(event_id = %event_id, "incoming event processed");
            }
            Err(_) => {
                tracing::error!(event_id = %event_id, "message receiver closed; event not delivered");
                // Only the first failure is kept; a later one adds nothing.
                let _ = self.failure.set("the message receiver was closed");
            }
        }
    }
}

/// Registers event handlers for messages in `room_id` and returns the
/// stream they feed. Handlers stay registered until the tracker is dropped.
///
/// Call before syncing starts. Messages are delivered through a bounded
/// channel; the handlers wait when it is full.
pub fn subscribe(
    client: &Client,
    room_id: &RoomId,
    profile: &ProfileName,
) -> Result<(MessageReceiver, DeliveryTracker)> {
    let room = joined_room(client, room_id, profile)?;
    let (tx, rx) = mpsc::channel(MESSAGE_CHANNEL_CAPACITY);
    let (processed_tx, processed_rx) = watch::channel(0);
    let delivery = Delivery {
        tx,
        queued: Arc::new(AtomicU64::new(0)),
        failure: Arc::new(OnceLock::new()),
    };

    // `Room::add_event_handler` registers the handlers for this room only.
    let messages = room.add_event_handler({
        let delivery = delivery.clone();
        move |event: SyncRoomMessageEvent, room: Room, info: Option<EncryptionInfo>| {
            let delivery = delivery.clone();
            async move {
                let Some(original) = event.as_original() else {
                    tracing::debug!(event_id = %event.event_id(), "ignoring redacted message");
                    return;
                };
                let message =
                    from_room_message(room.room_id(), original, live_encryption(info.as_ref()));
                delivery.deliver(message).await;
            }
        }
    });
    let encrypted = room.add_event_handler({
        let delivery = delivery.clone();
        // Only events the SDK could not decrypt arrive as `m.room.encrypted`.
        move |event: SyncRoomEncryptedEvent, room: Room| {
            let delivery = delivery.clone();
            async move {
                let Some(original) = event.as_original() else {
                    return;
                };
                tracing::debug!(event_id = %original.event_id, "event could not be decrypted");
                delivery
                    .deliver(undecryptable(room.room_id(), original))
                    .await;
            }
        }
    });
    tracing::info!(room_id = %room_id, "message event handlers registered");

    Ok((
        MessageReceiver {
            rx,
            processed: processed_tx,
        },
        DeliveryTracker {
            queued: delivery.queued,
            processed: processed_rx,
            failure: delivery.failure,
            _handlers: [
                client.event_handler_drop_guard(messages),
                client.event_handler_drop_guard(encrypted),
            ],
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matrix::test_support::api_error;
    use matrix_sdk::deserialized_responses::{
        TimelineEvent, UnableToDecryptInfo, UnableToDecryptReason,
    };
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk::ruma::{event_id, room_id, user_id};
    use serde_json::json;

    fn raw(value: serde_json::Value) -> Raw<AnySyncTimelineEvent> {
        Raw::new(&value).unwrap().cast_unchecked()
    }

    fn text(id: &str, body: &str, ts: u64) -> TimelineEvent {
        msg(id, "m.text", body, ts)
    }

    fn msg(id: &str, msgtype: &str, body: &str, ts: u64) -> TimelineEvent {
        TimelineEvent::from_plaintext(raw(json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": "@bob:matrix.localhost",
            "origin_server_ts": ts,
            "content": { "msgtype": msgtype, "body": body, "url": "mxc://matrix.localhost/x" },
        })))
    }

    fn encrypted(id: &str) -> TimelineEvent {
        TimelineEvent::from_utd(
            raw(json!({
                "type": "m.room.encrypted",
                "event_id": id,
                "sender": "@bob:matrix.localhost",
                "origin_server_ts": 5,
                "content": {
                    "algorithm": "m.megolm.v1.aes-sha2",
                    "ciphertext": "AwgAEnAC0123456789",
                    "device_id": "BOBDEVICEX",
                    "sender_key": "x",
                    "session_id": "y",
                },
            })),
            UnableToDecryptInfo {
                session_id: Some("y".to_owned()),
                reason: UnableToDecryptReason::MissingMegolmSession {
                    withheld_code: None,
                },
            },
        )
    }

    #[test]
    fn backward_page_is_reversed_not_sorted() {
        let room_id = room_id!("!room:matrix.localhost");
        // Newest first, as a backward page arrives. The timestamps disagree
        // with the server order on purpose: order must follow the server.
        let chunk = vec![
            text("$c", "third", 1),
            text("$b", "second", 3),
            text("$a", "first", 2),
        ];
        let page = page_from_response(room_id, chunk, Some("t_older".to_owned()));
        let bodies: Vec<_> = page
            .messages
            .iter()
            .map(|m| m.body.as_ref().unwrap().as_str())
            .collect();
        assert_eq!(bodies, ["first", "second", "third"]);
        assert_eq!(page.next_page.unwrap().as_str(), "t_older");
        assert_eq!(page.skipped_events, 0);
        let first = &page.messages[0];
        assert_eq!(first.event_id, event_id!("$a"));
        assert_eq!(first.sender, user_id!("@bob:matrix.localhost"));
        assert_eq!(first.room_id, room_id);
        assert_eq!(first.encryption, MessageEncryptionState::Plaintext);
    }

    #[test]
    fn empty_page_has_no_continuation() {
        let page = page_from_response(
            room_id!("!room:matrix.localhost"),
            vec![],
            Some("t".to_owned()),
        );
        assert!(page.messages.is_empty());
        assert!(page.next_page.is_none());
        let page = page_from_response(
            room_id!("!room:matrix.localhost"),
            vec![text("$a", "x", 1)],
            None,
        );
        assert!(page.next_page.is_none());
    }

    #[test]
    fn message_kinds_and_unsupported_types() {
        let room_id = room_id!("!room:matrix.localhost");
        let chunk = vec![
            msg("$img", "m.image", "cat.png", 4),
            msg("$e", "m.emote", "waves", 3),
            msg("$n", "m.notice", "bot says", 2),
            msg("$t", "m.text", "Hello\nworld 🚀", 1),
        ];
        let page = page_from_response(room_id, chunk, None);
        let kinds: Vec<_> = page.messages.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            [
                MessageKind::Text,
                MessageKind::Notice,
                MessageKind::Emote,
                MessageKind::Unsupported
            ]
        );
        assert_eq!(
            page.messages[0].body.as_ref().unwrap().as_str(),
            "Hello\nworld 🚀"
        );
        assert!(page.messages[3].body.is_none());
    }

    #[test]
    fn undecryptable_events_become_placeholders() {
        let room_id = room_id!("!room:matrix.localhost");
        let page = page_from_response(
            room_id,
            vec![encrypted("$enc"), text("$plain", "hi", 1)],
            None,
        );
        assert_eq!(page.messages.len(), 2);
        let utd = &page.messages[1];
        assert_eq!(utd.event_id, event_id!("$enc"));
        assert_eq!(utd.sender, user_id!("@bob:matrix.localhost"));
        assert_eq!(utd.encryption, MessageEncryptionState::Undecryptable);
        assert!(utd.body.is_none(), "ciphertext must not become a body");
    }

    #[test]
    fn non_messages_are_skipped() {
        let room_id = room_id!("!room:matrix.localhost");
        let state = TimelineEvent::from_plaintext(raw(json!({
            "type": "m.room.member",
            "state_key": "@bob:matrix.localhost",
            "event_id": "$m",
            "sender": "@bob:matrix.localhost",
            "origin_server_ts": 1,
            "content": { "membership": "join" },
        })));
        let reaction = TimelineEvent::from_plaintext(raw(json!({
            "type": "m.reaction",
            "event_id": "$r",
            "sender": "@bob:matrix.localhost",
            "origin_server_ts": 2,
            "content": { "m.relates_to": { "rel_type": "m.annotation", "event_id": "$t", "key": "👍" } },
        })));
        let redacted = TimelineEvent::from_plaintext(raw(json!({
            "type": "m.room.message",
            "event_id": "$x",
            "sender": "@bob:matrix.localhost",
            "origin_server_ts": 3,
            "content": {},
            "unsigned": { "redacted_because": {
                "type": "m.room.redaction", "event_id": "$y", "sender": "@bob:matrix.localhost",
                "origin_server_ts": 4, "redacts": "$x", "content": {}
            } },
        })));
        let malformed = TimelineEvent::from_plaintext(raw(json!({ "type": "m.room.message" })));
        let page = page_from_response(
            room_id,
            vec![malformed, redacted, reaction, state, text("$t", "ok", 1)],
            None,
        );
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.skipped_events, 4);
    }

    #[test]
    fn send_failures_distinguish_rejected_uncertain_and_not_sent() {
        for (status, code) in [
            (400, "M_BAD_JSON"),
            (403, "M_FORBIDDEN"),
            (413, "M_TOO_LARGE"),
            (429, "M_LIMIT_EXCEEDED"),
        ] {
            assert_eq!(
                classify_send_error(&api_error(status, code, "x")),
                SendFailure::Rejected,
                "{status} {code}"
            );
        }
        // The server may have stored the event before failing.
        for status in [408, 500, 502, 503, 504] {
            assert_eq!(
                classify_send_error(&api_error(status, "M_UNKNOWN", "x")),
                SendFailure::Uncertain,
                "{status}"
            );
        }
        let local = matrix_sdk::Error::SerdeJson(serde_json::from_str::<u8>("x").unwrap_err());
        assert!(matches!(
            classify_send_error(&local),
            SendFailure::NotSent(_)
        ));
    }

    #[tokio::test]
    async fn send_errors_map_to_user_guidance() {
        use crate::matrix::test_support::offline_client;
        let client = offline_client().await;
        let room = room_id!("!r:matrix.localhost");
        let profile = ProfileName::try_from("alice").unwrap();
        let map = |e| map_send_error(e, room, &profile, &client);

        match map(api_error(403, "M_FORBIDDEN", "User not in room")) {
            AppError::MessageRejected { reason, .. } => {
                assert!(reason.starts_with("permission denied"), "{reason}");
                assert!(reason.contains("User not in room"), "{reason}");
            }
            other => panic!("unexpected {other:?}"),
        }
        match map(api_error(429, "M_LIMIT_EXCEEDED", "Too many requests")) {
            AppError::MessageRejected { reason, .. } => assert!(reason.contains("rate limited")),
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            map(api_error(401, "M_UNKNOWN_TOKEN", "x")),
            AppError::SessionRejected(_)
        ));
        let uncertain = map(api_error(502, "M_UNKNOWN", "Bad gateway"));
        assert!(
            matches!(uncertain, AppError::MessageSendUncertain { .. }),
            "{uncertain:?}"
        );
        // The message tells the user not to resend blindly.
        assert!(uncertain.to_string().contains("unknown whether"));
    }

    #[tokio::test]
    async fn history_errors_are_classified() {
        use crate::matrix::test_support::offline_client;
        let client = offline_client().await;
        let room = room_id!("!r:matrix.localhost");
        let map = |status, code, used_token| {
            map_history_error(api_error(status, code, "x"), room, used_token, &client)
        };
        assert!(matches!(
            map(403, "M_FORBIDDEN", false),
            AppError::HistoryForbidden { .. }
        ));
        assert!(matches!(
            map(429, "M_LIMIT_EXCEEDED", false),
            AppError::RateLimited(_)
        ));
        assert!(matches!(
            map(401, "M_UNKNOWN_TOKEN", false),
            AppError::SessionRejected(_)
        ));
        // A 400 is blamed on the pagination token only if one was sent.
        assert!(matches!(
            map(400, "M_INVALID_PARAM", true),
            AppError::InvalidPaginationToken(_)
        ));
        assert!(matches!(
            map(400, "M_UNKNOWN", true),
            AppError::InvalidPaginationToken(_)
        ));
        assert!(matches!(
            map(400, "M_INVALID_PARAM", false),
            AppError::History { .. }
        ));
    }

    #[test]
    fn live_encryption_state_follows_sdk_info() {
        assert_eq!(live_encryption(None), MessageEncryptionState::Plaintext);
    }
}
