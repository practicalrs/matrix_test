# Phase 3.1 audit report

This is Step A of Phase 3.1: the review of the repository as it stood at
commit `e5e8030` ("matrix_test p13"), before any Phase 3.1 change. Each
finding ends with its **Status** after Step B: *fixed*, *documented* (a
known limitation or recommendation, no code change), or *kept* (reviewed,
no change needed).

Baseline before any change:

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
  `cargo test` all passed. There were 100 tests, all unit or offline; the
  two live tests passed without running, because their environment
  variables were not set.
- `cargo audit` reported no vulnerabilities and 5 warnings: `chrono`
  (unmaintained, transitive), `derivative` (unmaintained, transitive), and
  `serde`/`serde_core`/`serde_derive` 1.0.229 (yanked; `serde` is a direct
  dependency).
- The code had no `unwrap()`, `expect()`, `panic!` or `unreachable!`
  outside tests, and no `#[allow(...)]`.

## 1. Current architecture

A single crate with a library (`src/lib.rs`, so integration tests drive
the same code as the binary) and a thin binary (`src/main.rs`).

| Module | Responsibility |
|---|---|
| `cli` | clap definitions. Every argument is parsed into a typed value (Ruma IDs, domain newtypes) at the boundary. |
| `commands/*` | One file per command group: calls the application, prints results, sanitizes terminal output. |
| `app/application.rs` | `Application`: loads a profile's session, takes the profile lock, restores the client, coordinates sync, rooms and messages, and emits `AppEvent`s. |
| `app/events.rs`, `app/models.rs` | Application events (room diffs, messages, connection state) and result models. |
| `matrix/*` | Everything that calls the SDK: client construction, authentication, session file, sync, rooms, messages, and SDK-error to `AppError` mapping. |
| `domain/*` | Validated newtypes and enums (`ProfileName`, `HomeserverUrl`, `LoginIdentifier`, `SyncToken`, `StorePassphrase`, `MessageBody`, `RoomMembership`, ...). Uses Ruma identifiers; does not use the SDK client. |
| `config` | Filesystem layout, profile lock, private directory creation. No SDK. |
| `error` | One flat `thiserror` enum, `AppError`. |

## 2. Module responsibility assessment

- `domain`, `config` and `error` are cohesive and small.
- `matrix/*` is cohesive per file. `matrix/messages.rs` (770 lines, about
  half of them tests) covers history, sending, conversion and live
  delivery. That is large, but each section is self-contained. Splitting
  it is not justified.
- `app/application.rs` is the most complex file, because of `run_watch`.
  The complexity is inherent (sync loop, message consumer and shutdown in
  one task, with the checkpoint held until messages are handled), and the
  code is documented.
- **The CLI layer still contained SDK work.** `login`, `logout` and
  `whoami` bypassed `app` and used `MatrixClientFactory`, `matrix_sdk::Client`
  and `ErrorKind` directly. See finding M2.

## 3. Dependency analysis

Actual module dependencies (arrows mean "uses"):

```text
main -> cli, commands, config, error, matrix::synchronization (redaction)
commands -> app, cli, config, domain, error, matrix (login/logout/whoami)
app -> commands (!), config, domain, error, matrix
matrix -> app::models (!), domain, error
domain -> ruma identifiers only
error -> domain
```

Two cycles:

1. `app::application` imported `crate::commands::load_profile_session`,
   and `commands` depends on `app`.
2. `matrix::rooms` and `matrix::synchronization` imported
   `crate::app::models` (`RoomFilter`, `RoomCounts`, `LeavePlan`,
   `PredecessorRoom`), and `app` depends on `matrix`.

Rust allows cycles between modules of the same crate, so neither cycle
breaks the build. Both still blur the intended direction (finding M1).

SDK types leaking out of `matrix`:

- `app::application` holds a `matrix_sdk::Client` privately, which is
  expected: it owns the client. It also uses `matrix_sdk::sync::SyncResponse`
  in the watch callback, to read `limited` and `next_batch`.
- `commands::login` used `matrix_sdk::Client`, and `commands::whoami`
  used `ErrorKind` (finding M2).
- `app::models` exposes no SDK types.

## 4. Async task and channel inventory

### Tasks

| Task | Owner | Awaited by | Failure | Cancellation | Outlives owner? | Spawned twice? |
|---|---|---|---|---|---|---|
| `spawn_blocking(rpassword::prompt_password)` | `login` command | `login` (immediately) | `PasswordInput` error | not cancellable (blocking read); Ctrl+C kills the process | no | no, called once per login |
| SDK sync loop (`sync_with_result_callback`) | `Application::run_watch`, inside `select!` | `run_watch` | error returned to the caller | dropped when `shutdown` or the consumer finishes first | no, it is a future, not a task | no, one per `run_watch` call; `&mut self` prevents two at once |
| Message consumer (`consume` future) | `run_watch`, same `select!` | `run_watch` | `MessageDelivery` error ends the loop | dropped with the `select!` | no | no |
| SDK e2ee initialization tasks | SDK (started by `restore_session`) | `restore_with`, with a 10 s timeout | logged as a warning on timeout | not cancelled; after the timeout the command continues | yes, if the timeout fires (finding L5) | SDK-managed |
| SDK internal tasks (backups, event cache) | SDK | SDK | SDK | dropped with the `Client` | SDK-managed | SDK-managed |

The application calls `tokio::spawn` nowhere.

### Channels

| Channel | Type and capacity | Producer | Consumer | Message | Backpressure | Receiver closed |
|---|---|---|---|---|---|---|
| Live messages | `tokio::sync::mpsc`, bounded, 64 | SDK room event handlers (`Delivery::deliver`) | `consume` future in `run_watch` | `ChatMessage` | the handler awaits `send`, which holds up the SDK's sync processing; the consumer runs concurrently in the same `select!`, so it drains | `send` error, recorded as a failure, which stops the loop at the next response; never silently dropped |
| Processed count | `tokio::sync::watch<u64>` | `MessageReceiver::mark_processed` | `DeliveryTracker::wait_until_processed` (sync callback) | count | none (latest value) | `wait_for` error, reported as `MessageDelivery` |

### Shared state

| Item | Why | Assessment |
|---|---|---|
| `Arc<AtomicU64>` (`queued`) | handlers count queued messages; the sync callback reads the target | correct: handlers finish before the callback runs (confirmed in `matrix-sdk` 0.20, `Client::process_sync`) |
| `Arc<Mutex<Option<&'static str>>>` (`failure`) | first delivery failure | a write-once value in a `Mutex`; the guard is never held across `.await`. Simplify to `OnceLock` (finding L2). |
| `RefCell` (`on_event`, `WatchState`, `app_error`) | single-task shared mutability inside `run_watch` and `run_loop` | correct: no borrow is held across `.await`; the code documents this |
| `ProfileLock` (OS advisory file lock) | one writer per profile | correct for sync, join, leave, logout and messages; **login did not take it** (finding H2) |

No `RwLock` is used. Neither `std` nor `tokio` lock guards are held
across an await.

### Cancellation (Ctrl+C)

- `sync watch` and `messages watch` install `tokio::signal::ctrl_c` as
  the `shutdown` future. When it fires, the sync future is dropped (the
  in-flight long-poll is cancelled), messages already queued are printed,
  the event handlers are removed (drop guards), the client is dropped, and
  the process exits 0.
- Checkpoint writes contain no `.await`, so cancellation never interrupts
  one halfway.
- One-shot commands install no handler. Ctrl+C terminates the process
  (default SIGINT). This is safe for every on-disk write (atomic rename),
  but leaves a remote operation's outcome unknown (documented under crash
  behavior).
- Once tokio installs its SIGINT handler, a second Ctrl+C during the brief
  shutdown is swallowed (finding L6).

## 5. Error handling assessment

- `AppError` is one flat enum (about 45 variants) with structured fields:
  profile, room, path. Its messages state what failed and what to do. The
  categories in the phase spec map onto variants as follows:
  configuration (`DataDirUnavailable`, `HomeserverUrlRejected`),
  authentication (`InvalidCredentials`, `Authentication`), session
  (`SessionMissing`, `SessionMalformed`, `SessionRestore`,
  `SessionRejected`, ...), persistence (`Io`, `PermissionDenied`,
  `Serialize`, `CheckpointPersist`, `StoreOpen`), sync (`Sync`,
  `SyncCheckpointRejected`, `InvalidSyncCheckpoint`), rooms (`RoomNotKnown`,
  `Join*`, `Leave*`, `Predecessor*`), messaging (`History*`, `Message*`),
  and CLI input (handled by clap before `AppError` exists). A separate
  category layer would add a wrapper without new information. **Kept.**
- An uncertain remote outcome has its own variant
  (`MessageSendUncertain`), and a failed follow-up sync is reported
  alongside a successful join or leave, not instead of it. **Kept.**
- Error sources are preserved (`#[source]`). Sync errors are copied into
  a `Redacted` chain that strips `since=` tokens. **Kept.**
- `PredecessorsWouldBeLeft.rooms` was a preformatted `String` built in
  the application layer (finding L3).
- **Server-controlled error text reached the terminal unfiltered**
  (finding H1).
- **A corrupt `session.json` led to a dead end** (finding M3).

## 6. Persistence assessment

- `session.json` is written atomically: a 0600 temporary file, `fsync`,
  `rename`, then a directory `fsync`. Directories are created 0700. A
  warning is logged if the file is readable by others. **Kept.**
- Missing file, wrong version and malformed JSON each have their own
  error. A bad sync token is accepted on load and rejected only when used,
  so `sync once --initial` can repair it. **Kept.**
- The format has been compatible since Phase 1, and fixture tests cover
  Phase 1, Phase 2 and https/refresh-token files. **Kept.**
- The temporary file name is `.session.json.tmp-<pid>` and is created with
  `create_new`. A file left by a crashed process whose PID is later reused
  makes every save fail (finding L1).
- The SDK store holds the access token's session state, room state,
  crypto state, device keys and the SDK's own sync token. The application
  stores only what the SDK cannot rebuild: the homeserver URL, store path,
  store passphrase, `MatrixSession`, and the application checkpoint.
  No duplication. **Kept.**
- Read-only commands (`rooms list/show`, `whoami`) open the same SQLite
  stores while `sync watch` writes them, and session restoration may run
  crypto tasks. The SDK's cross-process crypto-store lock is not enabled
  (finding M5).

## 7. Matrix SDK usage assessment

| Area | What the app does | Assessment |
|---|---|---|
| Client construction | `Client::builder().sqlite_store(path, passphrase)`, request timeout 30 s, retry limit 2 or 10 | appropriate |
| Login | `matrix_auth().login_username(...).initial_device_display_name(...)` | appropriate |
| Restore | `restore_session(session, RoomLoadSettings::default())`, checks the user ID, waits for e2ee initialization up to 10 s | appropriate |
| Sync | `sync_once` with an explicit token (`Specific` / `NoToken`), `sync_with_result_callback` for the loop | appropriate; the application checkpoint is the only resume source, by design |
| Rooms | `client.rooms()`, `Room::display_name`, `Room::latest_encryption_state`, `join_room_by_id_or_alias`, `Room::leave` | appropriate; the predecessor walk duplicates the SDK's on purpose, to warn before `Room::leave` acts |
| History | `Room::messages` with a type filter, backward | appropriate; no caching expected |
| Send | `Room::send` with a fixed transaction ID and retries disabled | appropriate; at most one attempt, by design |
| Live events | `Room::add_event_handler` for `m.room.message` and `m.room.encrypted`, removed through drop guards | appropriate |
| E2EE | entirely the SDK's | appropriate |

The review found no manual protocol handling, no deprecated APIs and no
wrong assumptions about ordering. History keeps the server's order, and
the live stream uses SDK processing order. Delivery is documented as at
least once, and the checkpoint is a resume point, not a delivery
guarantee.

## 8. Security review findings (summary)

The full review is in `docs/security-review.md`. Findings: H1 (terminal
injection through error text), H2 (concurrent login), M5 (concurrent store
access), L1 (stale temp file). The rest are documented limitations:
plain-file secrets, password not zeroized, `--body` visible in process
lists, `RUST_LOG=trace` SDK output, and yanked `serde`.

## 9. Test coverage assessment

- Unit tests (100) cover the domain newtypes, CLI parsing, sync-token
  redaction, session file format and compatibility, atomic writes,
  history conversion, terminal sanitization, room diffing and path
  layout.
- **Not unit-tested:** the SDK-to-`AppError` mappings for join, leave,
  history, sync and send (finding M4).
- **Integration:** only login/restore/logout and wrong password. Sync,
  rooms, join, leave, invitation rejection, history, pagination, send and
  live receive had no automated test against Synapse. The live tests
  returned early and *passed* when their variables were missing, which
  looks like a pass (finding M4).

## 10. Prioritized findings

### Critical

None found. The review found no defect that is both likely to occur and
causes wrong results, a security breach or data loss.

### High

**H1. Server-controlled text is printed to the terminal unfiltered in errors.**
- *Where:* `main.rs` `main` (prints `{err}` and every `source()`),
  `commands::error_chain`, and the `rooms join` warning.
- *Why:* `JoinRejected.reason`, `MessageRejected.reason` and
  `HistoryForbidden.reason` carry the homeserver's error message, and SDK
  error sources include response text. A remote server's message can be
  relayed through the local homeserver (for example on a federated join).
- *Consequence:* ANSI or OSC escape sequences could clear the screen,
  rewrite earlier lines or set the terminal title. Normal output is
  already filtered; error output was not.
- *Solution:* render the whole error report through the same sanitizer
  (`printable_multiline`) before printing.
- **Status: fixed.**

**H2. `login` does not take the profile lock.**
- *Where:* `commands::login::login`.
- *Why:* every other writer takes `ProfileLock`. Two concurrent
  `login --profile X` runs both see no `session.json`, and the second one
  treats the first one's half-built SDK store as orphaned and deletes it.
- *Consequence:* the first run can save a session whose store was
  deleted or replaced, and the profile becomes unusable. It also leaves an
  unused device on the server. This requires two concurrent logins on one
  profile, so it is unlikely, but the result is data loss.
- *Solution:* create the profile directory, take the lock, re-check for
  an existing session, and only then clean up or create the store. On
  failure, release the lock and remove the lock file before removing the
  empty profile directory.
- **Status: fixed.**

### Medium

**M1. Module dependency cycles.**
- *Where:* `app::application` imports `commands::load_profile_session`,
  and `matrix::{rooms, synchronization}` import `app::models`.
- *Why / consequence:* the layer direction is not what the code claims
  (module docs say the CLI sits above `app`, and that `matrix` is the
  adapter). This makes it harder to reason about what a change affects.
- *Solution:* move `load_profile_session` into `app`. Move `RoomFilter`,
  `RoomCounts`, `LeavePlan` and `PredecessorRoom`, which are pure room
  concepts, into `domain::room`, and keep them re-exported from
  `app::models` so their public paths still work.
- **Status: fixed.**

**M2. The CLI layer performs Matrix SDK work.**
- *Where:* `commands::login` (`matrix_sdk::Client`, client factory,
  logout of a half-created device), `commands::logout` (restore, remote
  logout, deletion), and `commands::whoami` (`client.whoami()`,
  `ErrorKind`).
- *Why / consequence:* the spec says the CLI should not contain SDK
  details. These three commands could not be tested or reused without the
  CLI module.
- *Solution:* move the orchestration into `app::authentication`
  (`login`, `logout`, `whoami`). Add a `matrix::authentication::check_access_token`
  that returns a domain `AccessTokenStatus`. The commands keep only the
  password prompt and printing.
- **Status: fixed.**

**M3. A corrupt `session.json` is a dead end.**
- *Where:* the `AppError::SessionMalformed` and `UnsupportedSessionVersion`
  messages.
- *Why:* the message says "the profile must be logged in again", but
  `login` refuses because the file exists, and `logout` fails because it
  cannot load the file.
- *Consequence:* the user gets advice that cannot be followed.
- *Solution:* name the profile directory to delete, and say that the old
  device stays registered on the server.
- **Status: fixed.**

**M4. Test gaps.**
- *Where:* the SDK error mapping in `matrix/{rooms,messages,synchronization}.rs`,
  and `tests/live_homeserver.rs`.
- *Why / consequence:* the error mapping decides user guidance (for
  example retry or not, and "message may have been sent") but was
  untested. Live tests silently passed when skipped. No integration test
  covered sync, rooms, history, pagination, send or receive.
- *Solution:* add unit tests that build SDK errors (`M_FORBIDDEN`,
  `M_LIMIT_EXCEEDED`, `M_UNKNOWN_TOKEN`, 400/408/5xx). Mark live tests
  `#[ignore]` with a reason, and make them fail loudly when run without
  their environment. Add one end-to-end scenario test (two users) covering
  every feature, with temporary profiles.
- **Status: fixed.**

**M5. Read-only commands share the SDK stores with a running writer.**
- *Where:* `Access::ReadOnly` (`rooms list`, `rooms show`), and `whoami`.
- *Why:* restoring a session runs SDK crypto initialization tasks, and
  `rooms show` may persist the encryption state. The SDK's cross-process
  store lock is not configured, so two processes can write the crypto
  store.
- *Consequence:* SQLite serializes the writes, so corruption is unlikely,
  but crypto state written by two processes is not a supported SDK setup.
  No failures were observed.
- *Solution:* do not change behaviour in this phase (it is documented in
  the README as a feature). Record it as a known limitation, with
  `Client::builder().cross_process_store_locks_holder_name` as a Phase 4
  candidate.
- **Status: documented.**

### Low

**L1. A stale temporary session file blocks saving.**
`PersistedClientSession::save` uses `create_new` on
`.session.json.tmp-<pid>`. If an earlier crashed process with the same
PID left that file behind, every save fails. *Solution:* remove the
process's own temporary path before creating it. **Status: fixed.**
Temporary files from other PIDs (which contain secrets) are not swept up;
that is documented.

**L2. A write-once failure flag uses a `Mutex`.**
`matrix::messages::{Delivery, DeliveryTracker}`. *Solution:*
`Arc<OnceLock<&'static str>>`: same semantics, and no poisoning to
handle. **Status: fixed.**

**L3. The application layer preformats the predecessor list.**
`Application::leave_plan` built a `String` for
`AppError::PredecessorsWouldBeLeft`. *Solution:* carry
`Vec<PredecessorRoom>` and format it in the error's `Display`.
**Status: fixed.**

**L4. Operation durations are not logged.** Sync, history, send, join,
leave, login and restore log start and end but no duration. *Solution:*
add a `duration_ms` field to the completion logs. **Status: fixed.**

**L5. E2EE initialization may outlive the wait.** After 10 s,
`restore_with` continues while SDK tasks may still run. **Status:
documented.**

**L6. A second Ctrl+C during shutdown is swallowed.** This is tokio's
signal handler behaviour; the shutdown is short. **Status: documented.**

**L7. The room list sort allocates in its comparator.** `rooms::list`
lowercased both names on every comparison. *Solution:*
`sort_by_cached_key`. **Status: fixed.**

**L8. The membership mapping is duplicated.** `matrix::messages::joined_room`
re-implemented `rooms::membership`. *Solution:* reuse it.
**Status: fixed.**

**L9. `serde` 1.0.229 is yanked; `chrono` and `derivative` are unmaintained
(both transitive, through the SDK).** The spec forbids upgrades in this
phase without a reason. A yank is a reason to look, not an urgent fix.
**Status: documented** (recommendation: `cargo update -p serde` after
reviewing the changelog).

### Reviewed and kept

- Primitive fields. These are appropriate as they are: `version: u32`
  (format version), `sdk_store_path: PathBuf`, the counters (`usize`),
  `confirmed_by_tombstone`, `forgotten_before_sync`, CLI flags (`bool`),
  and server-provided reasons (`String`). Wrapping them would add types
  without adding guarantees.
- Naming. There are no ambiguous `data`/`manager`/`handler` names. The
  existing names (`Delivery`, `DeliveryTracker`, `WatchState`,
  `SyncContext`) say what they hold. No renames.
- `messages watch` checks for a checkpoint twice (command and
  application). This is intentional: the command fails before printing a
  header, and the application protects other callers.

## Step B result

Quality gates after the changes:

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean. No `#[allow]`
  was added.
- `cargo test`: 110 run and passed (102 library, 8 session-compatibility).
  There are 3 live tests, which `cargo test` lists as ignored. One library
  test (`unreachable_homeserver_leaves_no_profile_behind`) takes about 6 s,
  because it waits out the SDK's real retry backoff.
- `cargo test --test live_homeserver -- --ignored --test-threads=1`
  against the local Synapse 1.166: 3 passed (about 60 s).
- `cargo audit`: unchanged (no vulnerabilities, 5 warnings; see L9).

No new dependency, no version change, no new feature, and no change to
CLI behavior. The only changes are in messages: errors are filtered for
the terminal, and the corrupt-session hint changed. The persisted format
is unchanged (the fixture tests still pass).

### Recommendations for Phase 4

1. Enable the SDK's cross-process store lock, or route read-only commands
   through the running writer (M5).
2. Decide on a send strategy. The SDK's `RoomSendQueue`, with its local
   echo and persisted retries, would replace the one-shot send and its
   "uncertain" outcome.
3. Consider the SDK `EventCache` for history and gap filling, instead of
   uncached `/messages` pages and gap notices.
4. Add deduplication by event ID if exactly-once presentation is needed
   across restarts.
5. Move secrets to an OS keyring (`matrix::session` is the single place
   to change).
6. Review and apply the yanked-`serde` update separately (L9).
