# Matrix Rust Client — Phase 2
## Room Discovery and Synchronization

## 1. Objective

Extend the existing Rust Matrix client to support room discovery and synchronization.

The application should be able to:

1. Restore an existing Matrix session.
2. Perform an initial synchronization with the homeserver.
3. Persist the synchronization position.
4. Discover rooms known to the authenticated user.
5. Display joined, invited and left rooms.
6. Join a room using its ID or alias.
7. Run continuous synchronization.
8. Stop synchronization cleanly.
9. Resume synchronization after restarting the application.

The application remains a headless CLI client.

Do not implement a TUI or GUI.

The main engineering focus is:
- Matrix synchronization.
- Async task lifecycle.
- Persistent synchronization state.
- Room membership.
- Room metadata.
- Event-driven state updates.
- Error handling and graceful shutdown.

## 2. Existing environment

Continue using the Phase 1 environment.

| Property | Value |
|---|---|
| Matrix SDK | 0.20.x |
| Homeserver | `http://localhost:8008` |
| Server name | `matrix.localhost` |
| Alice | `@alice:matrix.localhost` |
| Bob | `@bob:matrix.localhost` |
| Database | SDK-managed SQLite |
| Server | Local Synapse |
| Async runtime | Tokio |

The existing Phase 1 functionality must remain operational:

- Login.
- Multiple profiles.
- Session persistence.
- Session restoration.
- Whoami.
- Logout.

Do not introduce a new authentication implementation.

## 3. New CLI commands

Add the following commands.

### 3.1 Perform one synchronization

```bash
matrix-chat --profile alice sync once
```

Behavior:

1. Restore Alice's existing session.
2. Construct the Matrix SDK client using the existing persistent SQLite store.
3. Read the previously persisted synchronization token, if available.
4. Perform one Matrix synchronization using `Client::sync_once`.
5. Allow the SDK to process the synchronization response and update its internal state.
6. Persist the returned `next_batch` synchronization token.
7. Display a synchronization summary.
8. Exit.

The command must work both for initial synchronization and subsequent synchronization requests.

On the first invocation, there will be no synchronization token. The SDK should perform an initial sync.

On subsequent invocations, use the previously persisted token.

### 3.2 Continuous synchronization

```bash
matrix-chat --profile alice sync watch
```

Behavior:

1. Restore the existing session.
2. Initialize the SDK client and persistent store.
3. Resume from the saved synchronization position, when available.
4. Start continuous synchronization using the Matrix SDK.
5. Keep the process running until interrupted.
6. Report connection and synchronization status.
7. Persist successful synchronization checkpoints.
8. Stop cleanly when receiving Ctrl+C.

Use the SDK's continuous synchronization API, preferably `sync_with_result_callback` where checkpoint persistence is needed.

Do not implement the Matrix `/sync` HTTP endpoint manually.

Do not implement your own `next_batch` polling loop.

Use the SDK's existing retry behavior for transient HTTP/network failures. Do not create an unrestricted retry loop around all errors.

If synchronization eventually fails, report the error and exit rather than silently pretending the client is still synchronized.

For cancellation, follow the SDK's documented cancellation approach. Avoid leaving background tasks running after the command exits.

### 3.3 List rooms

```bash
matrix-chat --profile alice rooms list
```

Display all rooms known to the client.

Support filtering:

```bash
matrix-chat --profile alice rooms list --state joined

matrix-chat --profile alice rooms list --state invited

matrix-chat --profile alice rooms list --state left

matrix-chat --profile alice rooms list --state all
```

Default state: `all`.

The room list should be retrieved from the SDK's local state, not by implementing raw HTTP calls to the Matrix API.

If no room information is available locally, explain that the user should run:

```bash
matrix-chat --profile alice sync once
```

Do not silently treat an empty local cache as proof that the user has no rooms on the server.

### 3.4 Show room details

```bash
matrix-chat --profile alice rooms show '!roomid:matrix.localhost'
```

Display:

- Room ID.
- Computed room display name.
- Membership state.
- Encryption state.

For encryption state, distinguish:

- Encrypted.
- Not encrypted.
- Unknown.

Do not treat an unknown encryption state as equivalent to an unencrypted room.

Use the Matrix SDK's room metadata and display-name functionality.

Do not manually calculate room display names based on room members.

If the display name cannot be calculated, fall back to the room ID.

### 3.5 Join a room

```bash
matrix-chat --profile alice rooms join '!roomid:matrix.localhost'
```

Joining by alias must also be supported:

```bash
matrix-chat --profile alice rooms join '#rust-playground:matrix.localhost'
```

Use the Matrix SDK's appropriate join API, such as `join_room_by_id_or_alias`.

This command should support:
- Joining a public room.
- Accepting an invitation to a room.

After successful joining, perform or request synchronization as necessary to populate the local room state.

Display the resulting room ID and membership state.

Do not implement room creation or leaving rooms in this phase.

## 4. Synchronization architecture

Use the Matrix SDK synchronization functionality.

Relevant SDK APIs include:

- `Client::sync_once`
- `Client::sync`
- `Client::sync_with_callback`
- `Client::sync_with_result_callback`
- `Client::rooms`
- `Client::joined_rooms`
- `Client::invited_rooms`
- `Client::left_rooms`
- `Client::rooms_stream`

Consult the documentation for the exact 0.20.x APIs before implementation.

Documentation:

https://docs.rs/matrix-sdk/0.20.0/matrix_sdk/struct.Client.html

### 4.1 Initial synchronization

The first synchronization request has no previous synchronization token.

The response contains a `next_batch` token.

This token represents the client's synchronization position. It must be used for subsequent incremental synchronization.

The SDK must remain responsible for:
- Sending synchronization requests.
- Processing Matrix events.
- Updating its persistent state.
- Maintaining room and membership information.

The application must not reimplement these responsibilities.

### 4.2 Persisting the synchronization token

Extend the Phase 1 persisted session structure.

Add:

```rust
sync_token: Option<String>
```

Use Serde's default handling so that existing Phase 1 session files without this field remain readable.

For example:

```rust
#[serde(default)]
sync_token: Option<String>
```

The synchronization token must be persisted whenever a successful `sync_once` completes.

For continuous synchronization, persist the latest successful `next_batch` after each successfully processed sync response.

Use the existing atomic session metadata persistence mechanism.

Important rules:

- Do not update the token on a failed synchronization.
- Do not discard an existing token when a sync fails.
- If checkpoint persistence fails, stop synchronization and report the error.
- Do not expose synchronization tokens in normal logs.
- Keep the token associated with its corresponding profile.

The SDK's persistent store and the application's session metadata are separate persistence mechanisms. Do not claim that updates to both files are transactionally atomic.

A crash between updating SDK state and writing session metadata may cause an older synchronization token to be reused. This should not result in the application claiming exactly-once event processing.

Use the SDK's standard event and state handling rather than attempting to solve this at the application layer.

### 4.3 Continuous synchronization lifecycle

The `sync watch` command should:

1. Restore the client.
2. Load the saved synchronization position.
3. Start synchronization.
4. Process synchronization responses through the SDK.
5. Persist checkpoints.
6. Respond to Ctrl+C.
7. Exit after completing the appropriate shutdown path.

Do not create multiple concurrent synchronization loops for one profile.

For this phase, assume one application process per profile. Document this constraint.

Do not implement a complex reconnection supervisor yet. Basic recovery should rely on the SDK's existing request retry mechanisms. More advanced recovery and backoff policies belong to a later phase.

## 5. Room discovery

Create application-level room models.

Suggested types:

```rust
pub struct RoomSummary {
    pub room_id: String,
    pub display_name: String,
    pub membership: RoomMembership,
    pub encryption: RoomEncryptionState,
}

pub enum RoomMembership {
    Joined,
    Invited,
    Left,
    Other(String),
}

pub enum RoomEncryptionState {
    Encrypted,
    NotEncrypted,
    Unknown,
}
```

These are application-level types. Avoid exposing Matrix SDK types directly to the CLI.

### 5.1 Room membership

Use the SDK to retrieve the following room categories:

- Joined rooms.
- Invited rooms.
- Left rooms.

The application should map SDK membership states to its own model.

Do not assume that every room in the SDK cache represents a currently joined room.

### 5.2 Room display names

Use the SDK's computed room display name.

The SDK considers room metadata, aliases and membership information when computing the display name.

Fall back to the room ID if no usable display name exists.

### 5.3 Encryption state

Use the SDK's room encryption state.

Represent the unknown state explicitly.

Do not implement encryption detection by manually parsing arbitrary room events.

## 6. Synchronization and room updates

The application should be able to observe changes to its room list.

For example:

- A new room invitation arrives.
- The user joins a room from another Matrix client.
- The user leaves a room from another client.
- Room metadata changes.

Consider using the SDK's `rooms_stream()` or room update subscription APIs.

Choose the simplest suitable mechanism supported by the current SDK.

The application should convert relevant SDK updates into application-level events.

Suggested application event types:

```rust
pub enum AppEvent {
    SyncStarted,

    SyncCompleted,

    RoomAdded(RoomSummary),

    RoomUpdated(RoomSummary),

    RoomRemoved(String),

    SyncFailed(String),

    ConnectionStateChanged(ConnectionState),
}
```

These are illustrative types. Adapt them to the actual SDK notification mechanisms.

The CLI may print relevant updates to stdout.

Do not print every empty sync response. Long polling can produce frequent synchronization cycles without meaningful application changes.

Do not print message contents in this phase.

## 7. Application architecture

Extend the existing Phase 1 structure.

Suggested project layout:

```text
matrix-chat/
|
+-- src/
    |
    +-- main.rs
    +-- cli.rs
    +-- config.rs
    +-- error.rs
    |
    +-- commands/
    |   +-- mod.rs
    |   +-- login.rs
    |   +-- whoami.rs
    |   +-- logout.rs
    |   +-- sync.rs
    |   +-- rooms.rs
    |
    +-- app/
    |   +-- mod.rs
    |   +-- application.rs
    |   +-- events.rs
    |   +-- models.rs
    |
    +-- matrix/
        +-- mod.rs
        +-- client_factory.rs
        +-- authentication.rs
        +-- session.rs
        +-- synchronization.rs
        +-- rooms.rs
```

Responsibilities:

| Module | Responsibility |
|---|---|
| `commands/sync.rs` | CLI synchronization commands |
| `commands/rooms.rs` | Room CLI commands |
| `app/application.rs` | Application-level orchestration |
| `app/events.rs` | Application event types |
| `app/models.rs` | Application-level room models |
| `matrix/synchronization.rs` | SDK synchronization integration |
| `matrix/rooms.rs` | Room discovery and membership operations |
| `matrix/session.rs` | Persisting and restoring session metadata and sync position |

Keep the Matrix SDK implementation isolated from CLI parsing and presentation.

Do not introduce unnecessary traits or generic frameworks.

## 8. Error handling

Handle the following scenarios:

- No saved session.
- Session restoration failure.
- Homeserver unavailable.
- Synchronization request failure.
- Synchronization timeout or cancellation.
- Invalid room ID or alias.
- Room not found.
- Join operation rejected.
- Permission denied.
- Invitation no longer valid.
- SQLite store unavailable.
- Invalid synchronization checkpoint.
- Session metadata persistence failure.

Use structured application errors.

Do not use `unwrap()` or `expect()` for normal runtime operations.

Do not convert every synchronization error into a generic network error. Preserve useful error information.

Do not silently discard errors from background tasks.

## 9. Logging and observability

Continue using `tracing`.

Support:

```bash
RUST_LOG=info matrix-chat --profile alice sync once

RUST_LOG=debug matrix-chat --profile alice sync watch
```

Log:

- Profile name.
- Authenticated user ID.
- Synchronization started.
- Initial or incremental synchronization.
- Synchronization completed.
- Room count changes.
- Room invitation received.
- Room joined.
- Synchronization stopped.
- Synchronization failure.
- Checkpoint persistence success or failure.

Never log:

- Passwords.
- Access tokens.
- Store passphrases.
- Raw serialized session metadata.

Avoid logging complete Matrix events or message contents.

## 10. Testing

Use the existing local Synapse server.

### Test 1 — Initial synchronization

```bash
matrix-chat --profile alice sync once
```

Expected:
- Session is restored.
- Initial synchronization completes.
- Synchronization token is persisted.
- Room information is available locally.

### Test 2 — Room listing

```bash
matrix-chat --profile alice rooms list
```

Expected:
- Joined rooms appear.
- Room IDs are displayed.
- Display names are calculated.
- Membership states are correct.

### Test 3 — Invitation

Use Element or another Matrix client to invite Alice to a new room.

Then:

```bash
matrix-chat --profile alice sync once
matrix-chat --profile alice rooms list --state invited
```

Expected:
- The invitation is detected.
- The room appears as invited.

### Test 4 — Accept invitation

```bash
matrix-chat --profile alice rooms join '!roomid:matrix.localhost'
```

Expected:
- The join operation succeeds.
- The room is eventually represented as joined.
- The resulting membership state is visible.

### Test 5 — Continuous synchronization

Start:

```bash
matrix-chat --profile alice sync watch
```

Using another Matrix client:
- Invite Alice to a room.
- Join another room as Alice.
- Change a room name.

Expected:
- Synchronization continues.
- Relevant room changes are observed or reflected in the local state.
- No message content is printed.

Stop the process using Ctrl+C.

Expected:
- The synchronization task stops.
- The application exits cleanly.
- No orphaned tasks remain.

### Test 6 — Resume after restart

Run continuous synchronization and stop it.

Then restart:

```bash
matrix-chat --profile alice sync watch
```

Expected:
- Existing session is restored.
- Synchronization resumes using the saved position.
- The client does not intentionally repeat a full initial sync.
- Existing room information remains available.

### Test 7 — Network interruption

1. Start continuous synchronization.
2. Stop or disconnect the Synapse container.
3. Observe SDK retry/error behavior.
4. Restart Synapse.
5. Verify the application's reported state.

Document actual SDK behavior and any limitations.

Do not build a sophisticated reconnection supervisor during this phase.

### Test 8 — Profile isolation

Repeat the synchronization and room-discovery operations using Bob.

Verify:
- Alice and Bob have independent synchronization tokens.
- Their room lists may differ.
- Their SQLite stores remain separate.
- Their session metadata remains independent.

## 11. Out of scope

Do not implement:

- Sending messages.
- Displaying message history.
- Timeline management.
- Message editing.
- Reactions.
- Typing notifications.
- Read receipts.
- Attachments.
- Push notifications.
- TUI or GUI.
- Room creation.
- Leaving rooms.
- Custom `/sync` HTTP implementation.
- Custom event store.
- Custom Matrix protocol implementation.
- Federation configuration.
- Custom encryption implementation.
- MLS.

Do not add `matrix-sdk-ui` yet.

The SDK may internally process and persist events received during synchronization. However, the application must not introduce its own message-history interface or message processing pipeline in this phase.

## 12. Definition of done

Phase 2 is complete when:

1. All Phase 1 functionality still works.
2. Alice can perform an initial synchronization.
3. Subsequent one-shot synchronization uses the saved token.
4. Synchronization checkpoints survive application restarts.
5. Alice can list joined, invited and left rooms.
6. Room IDs and display names are displayed correctly.
7. Encryption state is represented accurately, including unknown.
8. Alice can join a room by ID or alias.
9. Continuous synchronization runs until interrupted.
10. Room changes made by another Matrix client become visible.
11. Ctrl+C shuts down synchronization cleanly.
12. The client can resume synchronization after restarting.
13. Alice and Bob maintain independent synchronization state.
14. No message contents or credentials are exposed in logs.
15. Formatting, Clippy and tests pass.

## 13. Implementation instructions

Before coding:

1. Inspect the existing Phase 1 implementation.
2. Identify existing session persistence and client construction code.
3. Check current `matrix-sdk 0.20.x` APIs.
4. Inspect the official SDK persistent-session example.
5. Explain how synchronization tokens are maintained and persisted.
6. Present a short implementation plan.

Then implement Phase 2.

Preserve compatibility with existing Phase 1 session files.

Avoid rewriting working authentication code unless necessary.

Use the SDK for all Matrix protocol operations.

Do not invent API methods or copy obsolete examples.

After implementation:

- Run `cargo fmt --check`.
- Run `cargo clippy --all-targets -- -D warnings`.
- Run `cargo test`.
- Perform integration tests against the local Synapse instance where possible.
- Report implemented commands.
- Explain the synchronization lifecycle.
- Explain how the sync token is persisted and restored.
- Document any incomplete functionality.

The result should be a working headless Matrix client capable of discovering rooms and maintaining synchronized local Matrix state.
