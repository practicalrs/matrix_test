# Architecture

This document describes `matrix-chat` as implemented after Phase 3.1. It
is a headless Matrix client built on `matrix-sdk` 0.20 (the exact version
is pinned in `Cargo.lock`). For what the SDK and the protocol do for each
operation, see [sdk-responsibilities.md](sdk-responsibilities.md). For
what the client does not do, see
[known-limitations.md](known-limitations.md).

## 1. Components

One crate, built as a library (`src/lib.rs`) and a thin binary
(`src/main.rs`). The library exists so that integration tests drive
exactly the code the binary runs.

| Layer | Modules | Responsibility |
|---|---|---|
| CLI | `cli`, `commands/*`, `main` | Parse arguments into typed values (clap with each type's `FromStr`), prompt for the password, call the application, print results, filter remote text for the terminal, set the exit code. |
| Application | `app/application.rs`, `app/authentication.rs`, `app/events.rs`, `app/models.rs` | Open a profile (session file, lock, client), coordinate operations, decide when the sync checkpoint is saved, turn sync responses into `AppEvent`s. |
| Domain | `domain/*` | Validated newtypes and enums: `ProfileName`, `HomeserverUrl`, `LoginIdentifier`, `StorePassphrase`, `SyncToken`, `MessageBody`, `MessageLimit`, `MessagePaginationToken`, `RoomMembership`, `LeavePlan`, `AccessTokenStatus`, and others. Ruma identifiers (`OwnedRoomId`, `OwnedUserId`, `OwnedEventId`) are used as they are. |
| Matrix adapter | `matrix/*` | All calls into `matrix-sdk`: client construction, login and logout, the session file, sync, rooms, messages, and the translation of SDK errors into `AppError`. |
| Persistence | `matrix/session.rs`, `config.rs`, and the SDK's SQLite stores | `session.json` (atomic writes, 0600), the directory layout (0700), the profile lock. |
| Errors | `error.rs` | One `thiserror` enum, `AppError`, with structured fields and messages that tell the user what to do. |

## 2. Module responsibilities

| Module | Contents |
|---|---|
| `cli` | `Cli`, `Command`, and argument structs. All arguments are typed; there is no password argument. |
| `commands::login/logout/whoami` | The password prompt (`spawn_blocking` around `rpassword`) and printing. All other work is in `app::authentication`. |
| `commands::sync/rooms/messages` | Open an `Application` with the right `Access` and print models and events. |
| `commands` (mod) | `printable`, `printable_multiline` (terminal filtering), `error_chain`, `error_report`. |
| `app::authentication` | `login` (under the profile lock, with cleanup on failure), `logout`, `whoami`, and `load_profile_session`. |
| `app::application` | `Application`: `open`, `sync_once`, `watch`, `watch_messages`, `rooms`, `room`, `join`, `leave_plan`, `leave`, `message_history`, `send_text_message`. |
| `app::events` | `AppEvent`, `ConnectionState`, `diff_rooms`. |
| `app::models` | Results (`SyncSummary`, `JoinOutcome`, `LeaveOutcome`, `SessionInfo`, `WhoamiReport`) and re-exports of the domain models. |
| `matrix::client_factory` | `MatrixClientFactory::{build, restore, restore_with, check_homeserver}`, `RetryPolicy`. |
| `matrix::authentication` | `login_with_password`, `logout`, `check_access_token`. |
| `matrix::session` | `PersistedClientSession`: load, atomic save, checkpoint update, redacted `Debug`. This is the only module that writes secrets. |
| `matrix::synchronization` | `sync_once`, `run_loop`, sync error mapping, and `since=` token redaction for errors and logs. |
| `matrix::rooms` | Room listing and summaries, `join`, `leave_plan` (predecessor walk), `leave`, and error mapping. |
| `matrix::messages` | `history`, `send_text`, `subscribe` (live event handlers into a bounded channel), and event conversion. |
| `config` | `AppPaths`, `ProfilePaths`, `ProfileLock`, `create_private_dir`. No SDK. |

## 3. Dependency direction

```mermaid
flowchart TD
    main[main.rs] --> commands
    main --> cli
    commands[commands/*] --> app
    commands --> cli
    app[app/*] --> matrix
    app --> domain
    app --> config
    matrix[matrix/*] --> domain
    matrix --> sdk[(matrix-sdk / ruma)]
    domain[domain/*] --> ruma[(ruma identifiers)]
    error[error.rs] --> domain
    app --> error
    matrix --> error
    commands --> error
```

Phase 3.1 removed two cycles: `app` imported from `commands`, and
`matrix` imported from `app::models`. Now `domain` depends on nothing in
the crate, `matrix` does not depend on `app`, and `app` does not depend on
`commands`.

Two deliberate exceptions:

- `Application` owns a `matrix_sdk::Client` (privately), and its watch
  callback reads `matrix_sdk::sync::SyncResponse` (to get `limited` and
  `next_batch`). The orchestration lives in `app`; moving these into
  `matrix` would only add a pass-through layer.
- `main` uses `matrix::synchronization::redact_sync_token` for the log
  writer.

## 4. Authentication lifecycle

`login` (`app::authentication::login`):

1. Warn if the homeserver URL is plain HTTP to a non-local host.
2. Refuse if `session.json` exists (`AlreadyLoggedIn`), before anything is
   created on disk.
3. Create the profile directory (0700), take the **profile lock**, and
   check again for `session.json`.
4. Remove an orphaned SDK store (one left by an interrupted login: its
   passphrase was never saved, so it cannot be opened), then create the
   store directory.
5. Generate a 256-bit store passphrase. Build the client with an
   encrypted SQLite store. Check `/_matrix/client/versions`.
6. Only then prompt for the password. Send `m.login.password` through the
   SDK, with the device display name "matrix-chat development".
7. Write `session.json` atomically.
8. On any failure after step 3: log out the new device if one exists,
   delete the store, release the lock, remove the lock file and the empty
   profile directory, and return the original error.

`logout`: load the session, take the lock, restore the client, send
`/logout`, then delete `session.json`, the store, the lock file and the
profile directory. If the remote logout fails, nothing local is deleted.

`whoami`: restore from local data, then call `/account/whoami`. The result
is an `AccessTokenStatus` (`Accepted`, `DifferentUser`, `Rejected` or
`Unverified`). Only a failure to restore is an error.

## 5. Application startup and session restoration

Every command except `login` starts like this:

```mermaid
sequenceDiagram
    autonumber
    participant M as main
    participant C as commands::*
    participant A as Application::open
    participant S as matrix::session
    participant L as ProfileLock
    participant F as MatrixClientFactory
    participant SDK as matrix-sdk

    M->>M: Cli::parse (typed arguments; invalid input = usage error)
    M->>M: tracing subscriber (RUST_LOG, default matrix_chat=warn), RedactingStderr
    M->>C: run(command)
    C->>A: open(profile, Access)
    A->>S: load_profile_session: profile dir exists? read session.json
    S-->>A: PersistedClientSession (version checked, 0600 warning)
    alt Access::Exclusive or LongRunning
        A->>L: acquire (fails with ProfileLocked if held)
    end
    A->>F: restore_with(session, RetryPolicy)
    F->>SDK: Client::builder().sqlite_store(path, passphrase).build()
    F->>SDK: matrix_auth().restore_session(MatrixSession)
    F->>F: client.user_id() == saved user_id?
    F->>SDK: wait_for_e2ee_initialization_tasks (at most 10 s)
    F-->>A: Client
    A-->>C: Application { profile, session, client, lock }
    C->>A: operation(...)
    A-->>C: model / events
    C->>M: Ok or AppError
    M->>M: print error_report (filtered), exit code
```

Restoring makes no network request, except for whatever the SDK's
encryption setup sends. `whoami` is the only command that checks the
token with the server.

`Access` decides what is locked and how hard the SDK retries:

| Access | Lock | Retries | Used by |
|---|---|---|---|
| `ReadOnly` | none | 2 | `rooms list`, `rooms show` |
| `Exclusive` | profile lock | 2 | `sync once`, `rooms join/leave`, `messages history/send` |
| `LongRunning` | profile lock | 10 (about 3 minutes of backoff) | `sync watch`, `messages watch` |

`whoami` restores without a lock (it reads). `login` and `logout` take
the lock themselves.

## 6. Synchronization lifecycle

The checkpoint is the `next_batch` token of the last response that was
fully processed. It is stored in `session.json` as `sync_token`.

- **`sync once`**: read and validate the checkpoint, or none for
  `--initial`. Call `Client::sync_once` with `SyncToken::Specific` or
  `NoToken` and a server timeout of 0. Save the new checkpoint atomically.
  Report the room counts.
- **`sync watch` / `messages watch`**: `Application::run_watch` runs
  `Client::sync_with_result_callback` (30 s long-polls) inside a
  `tokio::select!` with the shutdown future and, for `messages watch`,
  the message consumer. After each response:
  1. (messages) wait until every queued message has been handed to the
     printer (`DeliveryTracker::wait_until_processed`);
  2. note whether the watched room's timeline was `limited` (a gap);
  3. if the response touched any room, take a new room snapshot;
  4. save the checkpoint. No `.await` follows this step, so cancellation
     cannot cut a write in half;
  5. emit `Connected` (the first time), `TimelineGap` and room diff events.
- **Errors**: the SDK retries network errors, 429 and 5xx with exponential
  backoff (0.5 s, 1 s, 2 s and so on, at most 60 s between tries; a 429's
  `retry_after` is honored). Its final
  error ends the loop, which emits `Disconnected`, and the command exits
  non-zero. A failed checkpoint write also ends the loop
  (`CheckpointPersist`). The SDK error is mapped to `SessionRejected`,
  `SyncCheckpointRejected` (a 400 on a sent `since`),
  `HomeserverUnreachable`, `LocalState` or `Sync`. `since=` values are
  removed from the error chain.
- **Cancellation**: Ctrl+C resolves `shutdown`. The sync future is
  dropped (the long-poll request is cancelled), messages already queued
  are printed, the event handlers are removed, and the process exits 0.

### Task, channel and shared-state inventory

| Item | Kind | Owner | Termination |
|---|---|---|---|
| Password prompt | `spawn_blocking` | `commands::login` | awaited immediately |
| Sync loop | future inside `select!` | `run_watch` | dropped on shutdown or consumer exit; returns on error |
| Message consumer | future inside `select!` | `run_watch` | dropped with the `select!` |
| Live messages | `mpsc::channel(64)` (`ChatMessage`) | producer: SDK event handlers; consumer: the `consume` future | a full channel makes the handler wait, which pauses SDK sync processing (backpressure). A closed channel is recorded as a failure, which stops the loop. Nothing is dropped silently. |
| Processed count | `watch::channel(u64)` | `MessageReceiver` to `DeliveryTracker` | sender gone: `MessageDelivery` error |
| `queued` | `Arc<AtomicU64>` | handlers increment; the callback reads | handlers finish before the SDK calls the callback (`Client::process_sync`) |
| `failure` | `Arc<OnceLock<&str>>` | first failed delivery | read by the callback before each checkpoint |
| `on_event`, `WatchState` | `RefCell` | `run_watch` (one task) | no borrow is held across `.await` |
| SDK e2ee init | SDK tasks | SDK | awaited up to 10 s in `restore_with` |

The application never calls `tokio::spawn`. The only shared mutability
outside `run_watch` is the OS file lock.

## 7. Room operations

All reads use the SDK's local state, which sync fills:

- `rooms list`: `client.rooms()` (or the joined, invited or left subset),
  summarized as ID, display name, membership and encryption state, sorted
  case-insensitively by name, then by ID.
- `rooms show`: as for list. For a joined room whose encryption state is
  still unknown, it also calls `Room::latest_encryption_state`, which
  queries the server and saves the answer.
- `rooms join`: `Client::join_room_by_id_or_alias` (accepts an invitation
  too), then one incremental sync. A failed sync is reported next to the
  successful join, not instead of it.
- `rooms leave`: `leave_plan` checks local state first. It refuses a room
  that is unknown, left, banned (read from the user's own member event) or
  knocked. It walks the `m.room.create` predecessor chain the way the SDK
  will, refuses if that chain would leave other rooms (unless
  `--include-predecessors`), and refuses cycles. Then `Room::leave`, one
  sync, and a report of the leave result, sync result, local state and
  each predecessor's state, separately.

### Leaving in detail

`rooms leave` reports four things separately: the leave result (`left` or
`invitation rejected`), whether the follow-up sync worked, the local state
afterwards, and each predecessor's state. If the sync fails after a
successful leave, it prints "Leave operation: successful /
Synchronization: failed" and exits 0, like `rooms join`.

Why local state is checked first: `Room::leave` returns `Ok` without
sending anything for a left or banned room, so success would otherwise be
reported falsely. `/sync` lists a room the user was banned from under
`leave`, and the SDK marks it `Left`, so the app reads the user's own
member event to tell a ban from a leave. Withdrawing a knock is out of
scope.

What `Room::leave` does: it sends `POST /rooms/{id}/leave` and marks the
room `Left` in the store. For an invitation it also calls `Room::forget()`,
which sends `/forget` and deletes the room from the store; a forget
failure is only logged by the SDK.

**Local state is not the same as the leave result.** A room missing from
local state after leaving is not a failure. It can mean the SDK forgot an
invitation, or the server forgot the room, and the app never re-adds a
room by hand. Synapse delivers the user's own leave event in the next
incremental sync, so in testing a rejected invitation was forgotten by the
SDK and then recorded again as `left` by the follow-up sync. The command
prints this case explicitly.

**Predecessor rooms (SDK semantics).** `Room::leave()` follows the chain of
`predecessor` fields in each room's `m.room.create` event, through rooms
the client knows locally, and stops at the first room it does not know. It
leaves every room in the chain that is joined, invited or knocked, up to 5
at a time. It returns an error only if the selected room fails; a failure
on a predecessor is only logged as a warning. It never follows successors,
so leaving an old, tombstoned room leaves only that room (tested).

The `predecessor` field is set by whoever created the newer room, and the
SDK does not check it. In testing, Bob created a room whose create event
named "P25 Victim", a room Alice had joined, as its predecessor, and
invited Alice. Rejecting that invitation through `Room::leave()` also
removed Alice from "P25 Victim". So the app:

- works out the chain the same way before calling the SDK;
- marks each predecessor as confirmed only if its own `m.room.tombstone`
  points back at the next room in the chain;
- refuses, and lists the affected rooms, when any predecessor would be
  left, unless `--include-predecessors` is given;
- after the leave, reports each predecessor's local state, because the SDK
  does not report a failed predecessor;
- refuses a cyclic chain: the SDK's loop has no cycle check and would not
  terminate.

The app does not send its own `/leave` request to get around this.

## 8. Message history retrieval

`messages history` (`matrix::messages::history`):

1. The room must be known and joined locally (`RoomNotKnown`,
   `RoomNotJoined`).
2. `Room::messages` backward, from `--from` or the latest event, limit
   1 to 100, filtered to `m.room.message` and `m.room.encrypted`. The SDK
   decrypts what it can.
3. The chunk (newest first) is reversed, not sorted by timestamp. Each
   event becomes a `ChatMessage`: text, notice or emote with a body;
   other types as `Unsupported`; undecryptable events as a placeholder
   without ciphertext. Malformed, redacted or non-message events are
   counted in `skipped_events`.
4. `end` becomes the next page token, unless the chunk was empty.

Nothing is cached by the application.

## 9. Message sending

`messages send` (`matrix::messages::send_text`):

1. The body was validated at the CLI boundary (`MessageBody`: not empty,
   not blank, at most 32 KiB once JSON-encoded, never altered).
2. The room must be joined locally.
3. `Room::send(text_plain)` with a transaction ID generated (and logged)
   here, a 30 s timeout and **retries disabled**. The SDK encrypts in
   encrypted rooms and shares room keys first.
4. Failures are classified:
   - **Rejected**: the server answered 4xx, other than 408. It did not
     store the event.
   - **Not sent**: no connection, or local preparation (encryption, store)
     failed.
   - **Uncertain**: a timeout, a dropped connection, 408 or 5xx. The event
     may exist. The error says to check the history before resending.

```mermaid
sequenceDiagram
    autonumber
    participant U as User / CLI
    participant A as Application
    participant MM as matrix::messages
    participant SDK as matrix-sdk
    participant HS as Homeserver

    rect rgb(240,240,255)
    note over U,HS: Outgoing (messages send)
    U->>A: send_text_message(room, MessageBody)
    A->>MM: send_text
    MM->>MM: joined_room? new TransactionId
    MM->>SDK: Room::send(content).with_transaction_id().disable_retry()
    SDK->>HS: (encrypted rooms) key query/claim, to-device room key
    SDK->>HS: PUT /rooms/{id}/send/m.room.message/{txn}
    HS-->>SDK: event_id, or error
    SDK-->>MM: Ok(event_id), or Err
    MM-->>A: SentMessage{AcceptedByHomeserver} or Rejected / NotSent / Uncertain
    A-->>U: print status and event ID, or the error
    end

    rect rgb(240,255,240)
    note over U,HS: Incoming (messages watch)
    U->>A: watch_messages(room, ctrl_c, on_event)
    A->>MM: subscribe: room event handlers, mpsc(64)
    loop each /sync response (SDK long-poll)
        HS-->>SDK: sync response (timeline, to-device keys)
        SDK->>SDK: store state, decrypt
        SDK->>MM: handler(m.room.message or m.room.encrypted)
        MM->>MM: convert to ChatMessage, queued += 1
        MM-)A: tx.send(ChatMessage) (waits if full)
        A->>U: consume: on_event(MessageReceived), mark_processed
        SDK->>A: on_response(SyncResponse)
        A->>A: wait until processed >= queued
        A->>A: save checkpoint (next_batch), atomic, no await
        A->>U: Connected / TimelineGap / room diff events
    end
    U-->>A: Ctrl+C (shutdown)
    A->>U: print messages still queued (checkpoint not advanced)
    A->>MM: drop tracker: handlers removed
    end
```

## 10. Incoming event processing

- Handlers are registered on the room (`Room::add_event_handler`) before
  the first sync request, and removed through drop guards.
- `m.room.message` gives a `ChatMessage` that is `Decrypted` if the SDK
  passed encryption info, or `Plaintext` otherwise. `m.room.encrypted` is
  dispatched only for events the SDK could not decrypt, and gives an
  `Undecryptable` placeholder. Redacted messages are ignored.
- Order is the SDK's processing order. Delivery is **at least once**: the
  checkpoint moves only after every message of a response is printed, so
  a crash or Ctrl+C can repeat messages but never skip them. The event ID
  identifies a message. There is no deduplication.
- A `limited` timeline produces a `TimelineGap` event. The missing
  messages are not fetched automatically; `messages history` reads them.
- `messages watch` requires an existing checkpoint, so the initial sync's
  history snapshot is never presented as new.

## 11. Persistence responsibilities

| Data | Where | Owner | Written |
|---|---|---|---|
| Homeserver URL, store path, store passphrase, `MatrixSession` (user ID, device ID, access token, optional refresh token), `version` | `profiles/<p>/session.json` (0600) | application (`matrix::session`) | at login. Format unchanged since Phase 1; fixture tests guard it. |
| Sync checkpoint (`sync_token`) | the same file | application | after each fully processed sync response, atomically |
| Room state, membership, room metadata, the SDK's own sync token | `profiles/<p>/sdk-store/` (SQLite, encrypted with the passphrase) | SDK | during sync and room operations |
| Olm/Megolm sessions, device keys, cross-signing state | `sdk-store/` (crypto store) | SDK | during sync, send and restore |
| Profile lock | `profiles/<p>/lock` (0600, advisory `flock`) | application | held by writers |
| Configuration | command-line flags only (`--profile`, `--data-dir`, `--homeserver` at login) | application | never stored separately |

Atomic write: a 0600 temporary file `.session.json.tmp-<pid>` (a stale one
from a crashed process with the same PID is removed first), `fsync`,
`rename`, then `fsync` of the directory. A failed checkpoint write leaves
both the file and the in-memory value at the previous token.

### Crash behavior

| Interrupted during | Effect | Recovery |
|---|---|---|
| Login, before `session.json` is written | an orphaned store, maybe a device on the server | the next login removes the store; the device stays (remove it from another client) |
| Writing `session.json` | old file or new file, never a mix | none needed. A stray `.tmp-<pid>` file with secrets may remain. |
| Sync, after the SDK stored a response but before the checkpoint | the next sync resends from the old token; the SDK processes the events again | automatic; `messages watch` may repeat messages |
| Join or leave, after the request was sent | outcome unknown locally | the next sync reflects the server's view |
| Leave, between `Room::leave` and the follow-up sync | local state says left; the server is authoritative | `sync once` |
| Message send, after the request was sent | the message may or may not exist; it is not retried | check `messages history` before resending |
