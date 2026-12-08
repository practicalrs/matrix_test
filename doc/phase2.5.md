# Matrix Rust Client — Phase 2.5
## Room Membership Management

## 1. Objective

Extend the existing Rust Matrix client with the ability to leave rooms and reject invitations.

The application should support:

1. Leaving a joined room.
2. Rejecting an invitation to a room.
3. Observing the resulting membership change through synchronization.
4. Reporting the resulting membership state.
5. Handling errors and unexpected membership states.

This phase builds on Phase 1 and Phase 2.

The application remains a headless CLI client.

The main engineering focus is:
- Matrix room membership semantics.
- SDK integration.
- State transitions.
- Synchronization after membership changes.
- Error handling.
- Correct treatment of room identifiers.

Do not implement room creation, kicking users, banning users or forgetting joined rooms in this phase.

## 2. Existing environment

Continue using the existing local Synapse instance.

| Property | Value |
|---|---|
| Matrix SDK | 0.20.x |
| Homeserver | `http://localhost:8008` |
| Server name | `matrix.localhost` |
| Alice | `@alice:matrix.localhost` |
| Bob | `@bob:matrix.localhost` |
| Database | SDK-managed SQLite |

Preserve all existing Phase 1 and Phase 2 functionality.

## 3. CLI command

Introduce:

```bash
matrix-chat --profile alice rooms leave <ROOM_ID>
```

Example:

```bash
matrix-chat --profile alice rooms leave \
    '!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg'
```

Expected behavior:

1. Restore Alice's existing Matrix session.
2. Retrieve the room from the SDK's local state.
3. Determine the current membership state.
4. Validate that the room can be left.
5. Execute the SDK room-leave operation.
6. Synchronize the client to observe the resulting membership state.
7. Display the result.

The command must work for both joined rooms and invited rooms.

Do not implement the Matrix `/leave` HTTP endpoint manually.

Use the Matrix SDK.

## 4. Membership handling

The command must distinguish between the following cases.

### 4.1 Joined room

When the current membership is `Joined`:

- Execute the SDK leave operation.
- Wait for the operation to complete.
- Perform synchronization if necessary.
- Confirm that the room is no longer joined.
- Report success.

Example output:

```text
Leaving room...

Room ID:    !example
Previous:   joined
Result:     left

Successfully left the room.
```

The application must not claim that the room has been left before the SDK operation succeeds.

### 4.2 Invited room

When the current membership is `Invited`:

- Execute the SDK leave operation.
- Treat this operation as rejection of the invitation.
- Report successful rejection.

Example:

```text
Rejecting invitation...

Room ID:    !example
Previous:   invited
Result:     invitation rejected

Successfully rejected the invitation.
```

Important: the current SDK documentation states that leaving an invited room also forgets it automatically.

Therefore, do not require the room to remain in the local `left` room list after rejecting the invitation.

### 4.3 Left room

If the user has already left the room, do not attempt another leave operation.

Return a useful message:

```text
The room is already in the left state.
```

### 4.4 Unknown room

If the room cannot be found in the SDK's local state:

```text
Room is not known locally.

Run:
matrix-chat --profile alice sync once

Then verify the room ID.
```

Do not attempt to construct an arbitrary room object or issue raw HTTP requests.

### 4.5 Banned or unsupported membership

If the room is in a banned or otherwise unsupported membership state, return a descriptive error.

Do not silently treat every non-joined room as invited.

## 5. Matrix SDK integration

Use the current Matrix SDK room API.

Relevant method:

```rust
room.leave().await?;
```

Documentation:

https://docs.rs/matrix-sdk/0.20.0/matrix_sdk/room/struct.Room.html

Before implementing:

1. Inspect the exact API and implementation behavior.
2. Verify how the SDK handles joined rooms.
3. Verify how it handles invited rooms.
4. Understand how it handles predecessor rooms.
5. Understand how the local store is updated.

Important SDK behavior:

The documented `Room::leave()` operation:

- Supports joined and invited rooms.
- Leaves predecessor rooms as well.
- Automatically forgets rooms that were in the invited state.
- Returns an error if leaving the current room fails.
- Only warns if leaving a predecessor fails.

This behavior must be considered when reporting the operation's outcome.

Do not implement custom membership state events.

Do not use raw HTTP calls to bypass the SDK.

## 6. Room identifiers

Support Matrix room identifiers as opaque values.

Both legacy and room-version-12 identifiers must work.

Examples:

```text
Legacy:
!opaque_id:matrix.localhost

Room version 12:
!opaque_id
```

Requirements:

- Parse identifiers using the Matrix SDK identifier types.
- Preserve the original identifier.
- Do not append the homeserver name.
- Do not extract a server name from a room ID.
- Do not normalize the room ID manually.

The leave operation should accept room IDs, not room aliases.

## 7. Application architecture

Keep membership operations inside the existing Matrix adapter.

Suggested interface:

```rust
pub struct MatrixService {
    // Existing SDK client
}

impl MatrixService {
    pub async fn leave_room(
        &self,
        room_id: &RoomId,
    ) -> Result<LeaveRoomResult>;
}
```

The exact method signature may be adapted to the existing codebase.

Suggested application-level result:

```rust
pub enum LeaveRoomResult {
    Left,
    InvitationRejected,
}
```

Consider additional result information if necessary to represent the SDK's predecessor-room behavior.

Do not expose SDK implementation details directly to the CLI.

The CLI should receive an application-level result and present it to the user.

Suggested module ownership:

```text
src/
|
+-- commands/
|   +-- rooms.rs
|
+-- app/
|   +-- models.rs
|   +-- application.rs
|
+-- matrix/
    +-- rooms.rs
```

Avoid unnecessary abstractions.

## 8. Synchronization and state consistency

Leaving a room and updating the application's local room list are related but separate operations.

After successfully executing the SDK leave operation:

1. Ensure the SDK has processed the membership transition.
2. Run synchronization if required.
3. Refresh the locally available room information.
4. Report the resulting state.

Do not assume that every homeserver retains departed rooms.

Matrix protocol behavior allows a homeserver to automatically forget a room when the user leaves, subject to the relevant capability.

Therefore:

- If the room remains locally available with membership `Left`, report `left`.
- If the room disappears from the local room list after successful departure, report that it was successfully left but is no longer retained locally.
- Do not interpret absence from the room list as proof that leaving failed.
- Do not recreate the local room entry manually.

The application must not confuse:
- A successful leave operation.
- The room remaining in local storage.
- The room remaining visible in the homeserver's `/sync` response.

These are distinct concepts.

## 9. Predecessor rooms

The current SDK documents that `Room::leave()` also attempts to leave predecessor rooms.

Investigate this behavior before implementation.

For example, consider an upgraded room where an older room points to a newer replacement room.

The SDK may leave both the selected room and its predecessors.

Requirements:

- Understand which rooms may be affected.
- Do not silently hide this behavior.
- Document the SDK's semantics in the README.
- Include a test or a documented limitation.
- Do not implement an alternative raw HTTP membership operation just to avoid SDK behavior.

If predecessor handling introduces additional user-visible consequences, report them clearly.

## 10. Error handling

Handle these cases:

- No saved session.
- Session restoration failure.
- Homeserver unavailable.
- Room not found locally.
- Invalid room identifier.
- Room already left.
- Room is banned.
- Leave operation rejected by homeserver.
- Insufficient permissions or unsupported membership transition.
- Rate limiting.
- Network failure.
- Synchronization failure after a successful leave.
- Local SDK storage failure.

An important distinction:

If leaving succeeds but the subsequent synchronization fails, do not report that leaving failed.

Report the two outcomes separately:

```text
Leave operation: successful
Synchronization: failed

The homeserver accepted the leave operation, but the
local room state could not be refreshed.
```

Preserve useful SDK error information.

Do not use `unwrap()` or `expect()` for ordinary runtime operations.

## 11. Logging

Continue using `tracing`.

Log:

- Profile name.
- Room ID.
- Previous membership state.
- Leave operation started.
- Leave operation succeeded or failed.
- Invitation rejection.
- Synchronization result.
- Final local membership state.

Never log:

- Access tokens.
- Passwords.
- Session metadata.
- Store passphrases.

Do not log complete Matrix events unnecessarily.

## 12. Testing

Use the existing local Synapse server and Alice/Bob accounts.

### Test 1 — Leave a joined room

1. Alice and Bob join a room.
2. Synchronize Alice.
3. Execute:

```bash
matrix-chat --profile alice rooms leave '!roomid'
```

Expected:
- The leave operation succeeds.
- Alice is no longer joined.
- Bob remains joined.
- Alice does not receive subsequent new room events.

Do not require the departed room to remain in the `left` list if the homeserver automatically forgets it.

### Test 2 — Reject an invitation

1. Bob creates a new room.
2. Bob invites Alice.
3. Synchronize Alice.

Verify:

```bash
matrix-chat --profile alice rooms list --state invited
```

Then:

```bash
matrix-chat --profile alice rooms leave '!roomid'
```

Expected:
- The invitation is rejected.
- Alice is no longer invited.
- The SDK's invited-room cleanup behavior is respected.

### Test 3 — Leave an already-left room

Attempt to leave the same room again.

Expected:
- No duplicate leave operation.
- A descriptive result indicating that the room is already left or no longer locally known.

### Test 4 — Leave an unknown room

Use a valid but nonexistent room ID.

Expected:
- A meaningful error.
- No raw HTTP fallback.

### Test 5 — Network interruption

1. Stop Synapse.
2. Attempt to leave a joined room.
3. Observe the SDK error.
4. Restart Synapse.
5. Retry.

Expected:
- Failures are reported honestly.
- The application does not claim success without confirmation.

### Test 6 — Two-profile isolation

Leave a room using Alice.

Verify:
- Alice is no longer joined.
- Bob is unaffected.
- Bob's local room state remains unchanged until his own synchronization processes relevant updates.

### Test 7 — Predecessor rooms

Where feasible, test an upgraded room with a predecessor.

Document whether the SDK leaves the predecessor as part of the operation.

## 13. Out of scope

Do not implement:

- Forgetting joined rooms as a separate user operation.
- Kicking other users.
- Banning users.
- Unbanning users.
- Room creation.
- Room upgrades.
- Room history retrieval.
- Sending messages.
- Timeline management.
- TUI or GUI.

Do not implement a custom Matrix membership protocol.

## 14. Definition of done

Phase 2.5 is complete when:

1. All Phase 1 functionality still works.
2. All Phase 2 functionality still works.
3. Alice can leave a joined room.
4. Alice can reject an invitation.
5. Already-left rooms are handled gracefully.
6. Unknown rooms produce meaningful errors.
7. Both legacy and v12 room IDs work.
8. The result distinguishes successful leave from successful synchronization.
9. Server-side automatic forgetting is handled correctly.
10. SDK predecessor-room behavior is understood and documented.
11. Alice and Bob remain isolated.
12. No credentials or sensitive session data are exposed in logs.
13. Formatting, Clippy and tests pass.

## 15. Implementation instructions

Before coding:

1. Inspect the existing Phase 1 and Phase 2 implementations.
2. Verify the current `matrix-sdk 0.20.x` room API.
3. Inspect the implementation of `Room::leave()`.
4. Explain the behavior for joined rooms, invited rooms and predecessor rooms.
5. Explain how the local room store changes after leaving.
6. Present a short implementation plan.

Then implement Phase 2.5 only.

Preserve all existing commands and behavior.

Do not implement future phases.

After implementation:

- Run `cargo fmt --check`.
- Run `cargo clippy --all-targets -- -D warnings`.
- Run `cargo test`.
- Perform integration tests against the local Synapse server.
- Report files changed.
- Document any limitations.

The result should be a reliable room membership operation implemented through the Matrix Rust SDK.
