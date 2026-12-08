# Matrix Rust Client — Phase 3
## Basic Messaging: History, Sending and Receiving

## 1. Objective

Extend the existing Rust Matrix client with basic messaging capabilities.

The application should support:

1. Retrieving historical messages from a room.
2. Paginating through room history.
3. Sending plain-text messages.
4. Receiving new messages continuously.
5. Displaying message metadata.
6. Processing messages in both encrypted and unencrypted rooms.
7. Handling unsupported message types and undecryptable events gracefully.

The application remains a headless CLI client.

The primary engineering focus:

- Matrix message events.
- Async event processing.
- Message pagination.
- Message serialization and domain models.
- End-to-end encryption integration.
- Event delivery through Tokio channels.
- Separation between protocol and application layers.

Do not implement a TUI or GUI.

Do not implement your own Matrix protocol or cryptographic functionality.

---

# 2. Existing environment

Continue using the existing project and local Synapse instance.

| Property | Value |
|---|---|
| Matrix SDK | 0.20.x |
| Homeserver | `http://localhost:8008` |
| Server name | `matrix.localhost` |
| Alice | `@alice:matrix.localhost` |
| Bob | `@bob:matrix.localhost` |
| Database | SDK-managed SQLite |
| Async runtime | Tokio |

The project already supports:

- Authentication.
- Multiple profiles.
- Persistent sessions.
- Session restoration.
- One-shot synchronization.
- Continuous synchronization.
- Synchronization checkpoint persistence.
- Room discovery.
- Room joining.
- Room leaving.
- Invitation rejection.
- Strongly typed application models.

All existing functionality must remain operational.

Use the actual dependency versions resolved in `Cargo.lock`.

Verify all Matrix SDK APIs against the installed version.

---

# 3. Functional scope

Phase 3 introduces three main operations:

| Operation | Description |
|---|---|
| Message history | Retrieve previous messages from a room |
| Send message | Send a plain-text message |
| Watch messages | Continuously receive new messages |

The first version supports:

- Plain-text messages (`m.text`).
- Notice messages (`m.notice`).
- Emote messages (`m.emote`).

For outgoing messages, implement plain-text messages only.

Do not implement attachments, images, video, audio or other specialized message types.

---

# 4. CLI interface

Introduce the following commands.

## 4.1 Retrieve message history

Command:

```bash
matrix-chat --profile alice messages history \
    --room '!roomid' \
    --limit 20
```

Expected behavior:

1. Restore Alice's existing session.
2. Retrieve the specified room from the Matrix SDK.
3. Verify that Alice is a joined member.
4. Request historical messages from the homeserver.
5. Convert supported message events into application-level models.
6. Display messages in chronological order.
7. Display pagination information if more history is available.

Default page size:

`20`

Allow configurable limits.

Use a reasonable upper bound, initially `100`, to prevent accidentally fetching excessive amounts of history.

Example output:

```text
Room: #rust-playground

TIME                  SENDER                         MESSAGE
2026-12-08 14:32:10   @alice:matrix.localhost        Hello Bob!
2026-12-08 14:32:45   @bob:matrix.localhost          Hi Alice!
2026-12-08 14:33:12   @alice:matrix.localhost        How are you?

3 messages displayed.

More history available.
Next page token: <opaque-token>
```

Do not print raw SDK event structures.

Do not print access tokens or synchronization tokens.

### Pagination

Support an optional pagination argument:

```bash
matrix-chat --profile alice messages history \
    --room '!roomid' \
    --limit 20 \
    --from '<pagination-token>'
```

Use the Matrix SDK's `MessagesOptions`.

For backward pagination:

- Use `MessagesOptions::backward()`.
- Use the response's `end` token as the continuation token.
- Pass that token as `from` to retrieve older messages.
- Stop pagination when no continuation token is available or no further events are returned.

Use a dedicated application type for this token:

```rust
pub struct MessagePaginationToken(String);
```

Do not reuse `SyncToken`.

They represent different protocol concepts.

Treat pagination tokens as opaque values.

Do not inspect, modify or construct pagination tokens manually.

The CLI should clearly indicate whether another page is available.

### Ordering

The API may return events in a direction different from the desired display order.

Normalize each returned page for chronological presentation.

Do not sort messages solely by timestamps, because timestamps do not establish causal ordering.

Preserve the server-provided event ordering and reverse a backward page where required by the API semantics.

Do not combine multiple pages without considering their pagination boundaries.

---

## 4.2 Send a message

Command:

```bash
matrix-chat --profile alice messages send \
    --room '!roomid' \
    --body "Hello Bob!"
```

Expected behavior:

1. Restore Alice's session.
2. Retrieve the room.
3. Verify that the room is joined.
4. Construct a plain-text Matrix message event.
5. Send the message through the Matrix SDK.
6. Wait for the SDK operation to return.
7. Display the resulting event ID and send outcome.

Example output:

```text
Sending message...

Room:       #rust-playground
Sender:     @alice:matrix.localhost
Message:    Hello Bob!

Status:     accepted by homeserver
Event ID:   $eventid
```

Use the appropriate Matrix SDK API:

```rust
RoomMessageEventContent::text_plain("Hello Bob!")
```

Then:

```rust
room.send(content).await?;
```

Consult the exact SDK API and its recommended transaction-ID handling before implementation.

Do not implement raw HTTP message sending.

### Sending semantics

There is an important distinction between:

- Message accepted by the homeserver.
- Message received by another homeserver.
- Message processed by the recipient's client.
- Message displayed to the recipient.
- Message read by the recipient.

The first version should only report successful completion of the SDK send operation as acceptance by the homeserver.

Do not claim that a message was delivered or read merely because the send request succeeded.

### Encryption

When the room is encrypted, the Matrix SDK must handle encryption automatically.

Do not:

- Encrypt message bodies manually.
- Generate encryption keys manually.
- Construct Megolm events.
- Implement encryption algorithms.
- Bypass the SDK encryption layer.

Use the E2EE functionality already enabled in Phase 1.

### Message body validation

Introduce or use the application-level `MessageBody` type.

Requirements:

- Preserve Unicode.
- Preserve multiline text.
- Handle empty input deliberately.
- Avoid accidental trimming that changes message content.
- Reject input exceeding a reasonable configured limit.
- Do not silently truncate messages.

The final maximum length should respect Matrix and SDK constraints.

The CLI must not expose secrets through command arguments or logs. Message contents themselves are not credentials, but avoid logging them automatically at INFO level.

### Ambiguous send outcomes

A network timeout does not prove that the message was not accepted.

If the SDK returns a transport error and the actual outcome is uncertain:

- Preserve the original error information.
- Do not automatically retry the send.
- Do not claim that the message definitely failed to reach the homeserver.
- Explain that the user should inspect room history before attempting another send.

Persistent send queues and recovery of uncertain sends belong to Phase 4.

---

## 4.3 Watch incoming messages

Command:

```bash
matrix-chat --profile alice messages watch \
    --room '!roomid'
```

Expected behavior:

1. Restore Alice's session.
2. Retrieve the requested room.
3. Verify that Alice is joined.
4. Register the Matrix room message event handler.
5. Start or reuse the existing continuous synchronization mechanism.
6. Process new incoming message events.
7. Convert supported events into application-level messages.
8. Print messages as they arrive.
9. Continue until Ctrl+C.

Example:

```text
Connected as @alice:matrix.localhost

Watching room: #rust-playground

[14:32:10] @bob:matrix.localhost:
Hello Alice!

[14:32:45] @alice:matrix.localhost:
Hi Bob!

[14:33:12] @bob:matrix.localhost:
How are you?
```

Use the existing Phase 2 continuous synchronization implementation.

Do not implement a second independent synchronization loop.

The message watcher should register its event handler before synchronization starts.

### Event handling

Use the current Matrix SDK event-handler mechanism.

Relevant APIs include:

- `Client::add_event_handler`
- `Client::add_room_event_handler`
- `Room::add_event_handler`

Use the mechanism that best fits the existing architecture.

Handle the appropriate room message synchronization event, including the room context.

The event handler should convert the received SDK event into an application-level event and send it through a Tokio channel.

Recommended channel:

```rust
tokio::sync::mpsc
```

Use a bounded channel.

Do not use an unbounded channel for incoming messages.

Do not silently discard events when the channel is full or closed.

For this phase, channel backpressure may slow event processing. More sophisticated event buffering and recovery belong to Phase 4.

### Important: event subscriptions

Do not use `Client::observe_events()` as the primary mechanism for delivering every chat message.

Its documentation explicitly states that observers only expose the most recent value and do not guarantee that every event will be observed.

Use the SDK event-handler mechanism for the message stream.

### Synchronization checkpoint

`messages watch` must use the existing persisted synchronization position.

If the profile has never completed an initial synchronization, report a useful error:

```text
No synchronization checkpoint is available.

Run:
matrix-chat --profile alice sync once

Then start message watching.
```

Do not label events from an initial synchronization snapshot as newly received live messages.

### Message filtering

The watcher should only print messages belonging to the requested room.

Ignore unrelated events.

Do not print room state events, typing events or membership changes as messages.

Do not print every empty synchronization response.

---

# 5. Message domain model

Use the strongly typed architecture established in Phase 2.6.

Do not introduce raw strings for semantic identifiers.

Suggested model:

```rust
pub struct ChatMessage {
    pub event_id: OwnedEventId,
    pub room_id: OwnedRoomId,
    pub sender: OwnedUserId,
    pub timestamp: DateTime<Utc>,
    pub kind: MessageKind,
    pub body: MessageBody,
    pub encryption: MessageEncryptionState,
}
```

Adapt the types to the existing domain module and available dependencies.

## 5.1 MessageBody

Use an application-specific newtype:

```rust
pub struct MessageBody(String);
```

Requirements:

- Private inner field.
- Explicit construction.
- Preserve message contents.
- Suitable Display implementation.
- Serialization support where required.
- Do not expose message contents through automatic Debug logging unless explicitly intended.

## 5.2 MessageKind

Use an enum:

```rust
pub enum MessageKind {
    Text,
    Notice,
    Emote,
    Unsupported,
}
```

Map supported Matrix message types into this enum.

The first outgoing implementation only needs `Text`.

## 5.3 MessageEncryptionState

Use an enum:

```rust
pub enum MessageEncryptionState {
    Plaintext,
    Decrypted,
    Undecryptable,
    Unknown,
}
```

Use SDK-provided encryption information where available.

Do not infer that a message was unencrypted merely because encryption metadata is unavailable.

If a message cannot be decrypted:

- Do not display raw ciphertext.
- Do not crash.
- Represent the message as undecryptable or an appropriate placeholder.
- Preserve its event ID and sender information when available.

## 5.4 MessagePaginationToken

Use a distinct type:

```rust
pub struct MessagePaginationToken(String);
```

Keep it separate from `SyncToken`.

## 5.5 Event identifiers

Use the existing Ruma types:

- `OwnedEventId`
- `OwnedRoomId`
- `OwnedUserId`

Do not convert them to strings in internal application models.

---

# 6. Historical message retrieval

Implement history retrieval in the Matrix adapter.

Suggested interface:

```rust
pub async fn get_message_history(
    &self,
    room_id: &RoomId,
    limit: MessageLimit,
    from: Option<&MessagePaginationToken>,
) -> Result<MessagePage>;
```

Suggested result:

```rust
pub struct MessagePage {
    pub messages: Vec<ChatMessage>,
    pub next_page: Option<MessagePaginationToken>,
}
```

The exact types may be adapted to the existing domain architecture.

### SDK integration

Use:

```rust
room.messages(options).await?
```

Relevant SDK types:

- `MessagesOptions`
- `Messages`
- `TimelineEvent`

Consult their actual definitions in the installed SDK version.

The SDK may return both room events and state events.

Only convert relevant message events into `ChatMessage`.

Do not accidentally display state events as messages.

### Encryption and history

The SDK should perform decryption where possible.

Some individual messages may remain undecrypted.

Do not fail the entire history request because one message cannot be decrypted.

Represent that message appropriately and continue processing the page.

### Persistence

Do not create a second message database in this phase.

Do not assume that `Room::messages()` automatically persists fetched history in the SDK Event Cache.

Treat the response as a page of data returned to the application.

A dedicated persistent message cache can be evaluated later if there is a concrete requirement.

---

# 7. Sending messages

Implement sending in the Matrix adapter.

Suggested interface:

```rust
pub async fn send_text_message(
    &self,
    room_id: &RoomId,
    body: MessageBody,
) -> Result<SentMessage>;
```

Suggested result:

```rust
pub struct SentMessage {
    pub room_id: OwnedRoomId,
    pub event_id: OwnedEventId,
    pub sender: OwnedUserId,
    pub status: SendStatus,
}
```

Suggested status:

```rust
pub enum SendStatus {
    AcceptedByHomeserver,
}
```

Adapt this to the actual SDK response.

### Requirements

- Only joined rooms can be used for outgoing messages.
- Use Matrix SDK message content types.
- Use the SDK's transaction identifier support where appropriate.
- Let the SDK encrypt messages in encrypted rooms.
- Return the server-provided event ID.
- Do not manually generate message event JSON.
- Do not implement automatic retries.
- Do not create a local message outbox in this phase.

The server remains authoritative regarding permissions and membership.

A local precondition check does not guarantee that the server will accept the event.

---

# 8. Application events and architecture

Extend the existing application-level event model.

Suggested events:

```rust
pub enum AppEvent {
    MessageReceived(ChatMessage),
    MessageSendSucceeded(SentMessage),
    MessageSendFailed(MessageSendError),
}
```

Adapt the types to the existing architecture.

Suggested module structure:

```text
src/
|
+-- domain/
|   +-- room.rs
|   +-- message.rs
|   +-- synchronization.rs
|
+-- app/
|   +-- application.rs
|   +-- events.rs
|   +-- models.rs
|
+-- commands/
|   +-- messages.rs
|
+-- matrix/
    +-- messages.rs
    +-- synchronization.rs
    +-- client_factory.rs
```

Responsibilities:

| Module | Responsibility |
|---|---|
| `commands/messages.rs` | CLI command implementation |
| `domain/message.rs` | Message-related application types |
| `matrix/messages.rs` | History retrieval, message conversion and sending |
| `matrix/synchronization.rs` | Continuous synchronization and event handler registration |
| `app/events.rs` | Application-level message events |
| `app/application.rs` | Coordination between Matrix adapter and CLI |

Keep Matrix SDK types inside the Matrix adapter wherever practical.

Do not introduce a custom message protocol.

Do not add `matrix-sdk-ui` in this phase.

---

# 9. Reliability and delivery semantics

Phase 3 introduces basic message handling, not a fully reliable messaging subsystem.

Be explicit about these limitations.

### 9.1 Event identity

Every received message should preserve its Matrix event ID.

This provides a stable identifier for subsequent deduplication and event reconciliation.

Do not identify messages by sender and timestamp.

### 9.2 Duplicate events

Do not claim exactly-once event processing.

A message may appear in both a history result and a live event stream.

The event ID should be retained so that a later phase can reconcile them.

Persistent deduplication and recovery belong to Phase 4.

### 9.3 Ordering

Do not assume that the order of message arrival is a globally agreed real-time order.

Preserve Matrix-provided event and pagination ordering.

Do not use timestamps alone to infer causality.

### 9.4 Sending failures

A timeout may leave the outcome uncertain.

Do not automatically send a second message after an ambiguous failure.

Persistent outbox handling, retry policies, and send-state recovery belong to Phase 4.

### 9.5 Receiving failures

The application must report synchronization errors.

Do not silently terminate background event processing.

The existing Phase 2 cancellation and synchronization behavior must remain intact.

---

# 10. Logging and terminal output

Continue using `tracing`.

Support:

```bash
RUST_LOG=info matrix-chat --profile alice messages history \
    --room '!roomid' --limit 20

RUST_LOG=debug matrix-chat --profile alice messages watch \
    --room '!roomid'
```

Log:

- Profile name.
- Room ID.
- History request started.
- Number of messages retrieved.
- Pagination availability.
- Message send started.
- Message send completed.
- Event handler registered.
- Incoming event processed.
- Synchronization stopped.
- Errors.

Never log:

- Passwords.
- Access tokens.
- Store passphrases.
- Serialized session metadata.
- Raw encrypted message payloads.

Do not log message bodies automatically.

### Terminal safety

Messages are untrusted user input.

Ensure that terminal output cannot execute arbitrary ANSI escape sequences embedded in message content.

Preserve ordinary Unicode and line breaks while safely handling control characters.

Do not use raw `Debug` formatting for Matrix event objects.

---

# 11. Error handling

Handle at least:

- No saved session.
- Session restoration failure.
- Unknown room ID.
- Room not joined.
- Room history inaccessible.
- Homeserver unavailable.
- History pagination failure.
- Invalid pagination token.
- Empty message body.
- Message exceeds allowed size.
- Message send rejected.
- Insufficient permissions.
- Encrypted message cannot be decrypted.
- Unsupported message type.
- Channel receiver closed.
- Event processing failure.
- Synchronization failure.
- Ctrl+C cancellation.

Preserve useful SDK error information.

Do not convert all failures into generic network errors.

Distinguish between:
- A message definitely rejected by the homeserver.
- A request that failed locally.
- An operation whose remote outcome may be uncertain.

---

# 12. Testing

Use Alice and Bob against the existing local Synapse server.

## Test 1 — Historical messages

1. Open a room through Element.
2. Send several messages.
3. Retrieve the history using Alice's Rust client.

Command:

```bash
matrix-chat --profile alice messages history \
    --room '!roomid' \
    --limit 20
```

Expected:
- Messages are retrieved.
- Sender IDs are correct.
- Event IDs are correct.
- Timestamps are represented correctly.
- Messages are displayed chronologically.
- No state events are displayed as messages.

## Test 2 — Pagination

Create a room with more messages than the configured page limit.

Retrieve the first page:

```bash
matrix-chat --profile alice messages history \
    --room '!roomid' \
    --limit 5
```

Retrieve the next page using its continuation token.

Expected:
- Older messages are returned.
- Pages do not contain accidental duplicates at their boundaries.
- Pagination terminates when no further events are available.
- Event IDs remain stable.

## Test 3 — Send plain-text message

Alice sends:

```bash
matrix-chat --profile alice messages send \
    --room '!roomid' \
    --body "Hello Bob!"
```

Expected:
- Server accepts the message.
- Client displays the returned event ID.
- Alice's event appears in subsequent room history.
- Bob can retrieve the message.

## Test 4 — Unicode and multiline content

Send:

```bash
matrix-chat --profile alice messages send \
    --room '!roomid' \
    --body $'Hello Bob!\nHow are you? 🚀'
```

Expected:
- Unicode is preserved.
- Newlines are preserved.
- History displays the original content.

## Test 5 — Receive a message

Start Alice's watcher:

```bash
matrix-chat --profile alice messages watch \
    --room '!roomid'
```

From Bob's Element client, send several messages.

Expected:
- Alice receives the events without restarting.
- Sender identity is correct.
- Event ID is preserved.
- The correct room is reported.
- The watcher ignores unrelated events.

## Test 6 — Two Rust clients

Run Alice and Bob as independent client processes.

Have Bob watch the room while Alice sends messages.

Expected:
- Bob receives Alice's messages.
- Alice and Bob use different profiles and SDK stores.
- Both clients retain independent synchronization positions.

## Test 7 — Encrypted room

Use a room with Matrix E2EE enabled.

1. Make sure Alice and Bob have joined the room.
2. Synchronize both clients.
3. Send a message from Alice.
4. Receive it using Bob.
5. Retrieve the message through Bob's history command.

Expected:
- The SDK transparently encrypts outgoing messages.
- Bob's SDK decrypts the message when the required key is available.
- The displayed body is plaintext only after successful decryption.
- No custom encryption code is introduced.
- Undecryptable messages do not crash the application.

Test both history retrieval and live reception.

## Test 8 — Empty room

Retrieve history from a newly created room with no messages.

Expected:
- Successful empty result.
- No panic.
- No fabricated pagination token.

## Test 9 — Non-member

Attempt to retrieve history and send a message using an account that has left the room.

Expected:
- Meaningful error.
- No false success result.

## Test 10 — Network interruption during send

1. Stop Synapse.
2. Attempt to send a message.
3. Observe the SDK result.
4. Restart Synapse.
5. Inspect the room history.

Expected:
- The application does not automatically retry.
- The error does not incorrectly claim definite non-delivery when the outcome is uncertain.
- The user can inspect history before sending again.

## Test 11 — Graceful shutdown

Run:

```bash
matrix-chat --profile alice messages watch \
    --room '!roomid'
```

Press Ctrl+C.

Expected:
- Event processing stops.
- Continuous synchronization is cancelled.
- No orphaned Tokio tasks remain.
- The process exits cleanly.
- The existing synchronization checkpoint remains usable.

---

# 13. Out of scope

Do not implement in Phase 3:

- TUI or GUI.
- Room creation.
- Room invitations.
- Attachments.
- Images.
- Video.
- Audio.
- Message editing.
- Message redaction.
- Reactions.
- Threads.
- Replies.
- Read receipts.
- Typing notifications.
- Unread counts.
- Push notifications.
- Message search.
- Local persistent message cache.
- Durable outgoing message queue.
- Automatic message retries.
- Exactly-once delivery guarantees.
- Cross-process message synchronization.
- Federation testing.
- Custom encryption.

These features should be considered in subsequent phases.

---

# 14. Definition of done

Phase 3 is complete when:

1. All previous phases remain operational.
2. Alice can retrieve historical room messages.
3. History pagination works.
4. Message event IDs are preserved.
5. Messages are displayed in chronological order.
6. Alice can send plain-text messages.
7. The SDK handles encryption automatically for encrypted rooms.
8. Alice can receive new messages continuously.
9. Message events are delivered to the application through bounded Tokio channels.
10. Unsupported events are handled safely.
11. Undecryptable messages do not crash the client.
12. Network errors are reported honestly.
13. Ctrl+C stops message watching cleanly.
14. No credentials or raw ciphertext are exposed in logs.
15. Both Alice and Bob can exchange messages using independent profiles.
16. Encrypted-room messaging is tested.
17. Existing session and synchronization state remain intact.
18. Formatting, Clippy and tests pass.

---

# 15. Implementation instructions for Claude

Before writing code:

1. Inspect the complete existing project.
2. Review Phase 2.6 domain types.
3. Inspect the current synchronization implementation.
4. Inspect the existing application event architecture.
5. Verify the exact `matrix-sdk 0.20.x` API.
6. Review `Room::messages`, `MessagesOptions` and `Messages`.
7. Review `Room::send` and the transaction-ID API.
8. Review the current event-handler API for `SyncRoomMessageEvent`.
9. Verify how encrypted events are exposed to event handlers.
10. Present a short implementation plan.

Then implement Phase 3 only.

### Implementation constraints

- Preserve all previous functionality.
- Do not rewrite the application from scratch.
- Do not introduce a TUI.
- Do not implement raw Matrix HTTP endpoints.
- Do not implement custom encryption.
- Do not create a second synchronization loop.
- Do not introduce a separate message database.
- Do not use `matrix-sdk-ui`.
- Do not introduce automatic retries.
- Do not claim exactly-once processing.
- Reuse the domain types introduced in Phase 2.6.
- Introduce additional newtypes only where they represent meaningful concepts.
- Keep Matrix SDK types isolated in the Matrix adapter.
- Avoid unnecessary dependencies.

Use the official Matrix SDK documentation for the exact installed version.

### Final verification

Run:

```bash
cargo fmt --check

cargo clippy --all-targets -- -D warnings

cargo test
```

Run integration tests against the local Synapse instance whenever possible.

After implementation, provide:

1. Summary of the implemented features.
2. New CLI commands.
3. New domain types.
4. Explanation of message history pagination.
5. Explanation of the live event-processing architecture.
6. Explanation of encrypted message handling.
7. Explanation of sending semantics and limitations.
8. Tests performed and their results.
9. Remaining limitations.

The result should be a working headless Matrix client capable of sending, receiving and retrieving text messages in both encrypted and unencrypted rooms.
