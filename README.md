# matrix-chat

A small headless Matrix client in Rust, built on `matrix-sdk` 0.20. It is
a development and learning project: a clear, tested baseline for studying
the Matrix Rust SDK and Synapse, not a client for everyday use.

What it does:

- **Authentication** (Phase 1): password login, multiple profiles, a
  persistent encrypted SQLite store, session restoration in a new process,
  `whoami` and logout.
- **Synchronization** (Phase 2): initial, one-shot and continuous sync,
  with a checkpoint saved after each processed response.
- **Rooms** (Phases 2 and 2.5): list joined, invited and left rooms; show
  one room; join by room ID or alias; leave rooms and reject invitations.
- **Messages** (Phase 3): page through history, send plain text, watch a
  room for new messages, in encrypted and unencrypted rooms.
- **Type safety** (Phase 2.6): Ruma identifiers and validated newtypes at
  every boundary.
- **Review and polish** (Phase 3.1): see `docs/`.

Phase specifications are in `doc/`. Technical documentation is in `docs/`:

| Document | Contents |
|---|---|
| [docs/architecture.md](docs/architecture.md) | Components, layers, lifecycles, tasks and channels, persistence, crash behavior |
| [docs/sdk-responsibilities.md](docs/sdk-responsibilities.md) | What the application, the SDK and the protocol each do |
| [docs/security-review.md](docs/security-review.md) | Security findings and limitations |
| [docs/known-limitations.md](docs/known-limitations.md) | What the client does not do |
| [docs/audit-phase3.1.md](docs/audit-phase3.1.md) | The Phase 3.1 audit and what changed |

## Prerequisites

- Stable Rust (edition 2024; tested with Rust 1.100).
- For the live tests and real use: a Matrix homeserver. The repository's
  `docker-compose.yml` runs Synapse with PostgreSQL. It needs Docker and a
  `.env` file with `POSTGRES_PASSWORD=...`.

## Build

```bash
cargo build            # binary: target/debug/matrix-chat
cargo test             # unit and offline tests; live tests are listed as ignored
cargo fmt --check && cargo clippy --all-targets -- -D warnings
```

SQLite is compiled in (`matrix-sdk/bundled-sqlite`), so no system
`libsqlite3-dev` is needed.

## Local homeserver

`docker compose up -d` starts Synapse on `http://localhost:8008` with server
name `matrix.localhost`. The homeserver URL and the server name are different
things: `--homeserver` takes the URL, and `--user` takes either a localpart
(`alice`) or a full user ID (`@alice:matrix.localhost`).

Create test users with Synapse's own tool:

```bash
docker compose exec synapse register_new_matrix_user http://localhost:8008 -c /data/homeserver.yaml
```

## Profiles

Every command takes `--profile NAME` (default `default`). A profile is one
logged-in device with its own session file, SDK store and sync checkpoint.
Profiles share nothing, so `alice` and `bob` can run side by side. A
profile name may contain ASCII letters, digits, `-` and `_` (at most 64
characters). `--data-dir DIR` replaces the platform data directory
(`~/.local/share/matrix-chat` on Linux).

## Usage

```bash
# Log in (the password is prompted for and never echoed or stored)
cargo run -- --profile alice login --homeserver http://localhost:8008 --user alice
cargo run -- --profile bob   login --homeserver http://localhost:8008 --user bob

# Restore the saved session, in a new process, without a password
cargo run -- --profile alice whoami

# Log out on the server and delete the profile's local data
cargo run -- --profile alice logout
```

### Synchronization and rooms

```bash
# One sync: initial the first time, then incremental from the saved checkpoint
cargo run -- --profile alice sync once
cargo run -- --profile alice sync once --initial   # ignore the checkpoint

# Sync continuously; prints room changes (no messages). Stop with Ctrl+C.
cargo run -- --profile alice sync watch

# Rooms from local state (run `sync once` first to refresh)
cargo run -- --profile alice rooms list                  # --state all (default)
cargo run -- --profile alice rooms list --state joined   # joined | invited | left
cargo run -- --profile alice rooms show '!roomid:matrix.localhost'

# Join by ID or alias; also accepts a pending invitation
cargo run -- --profile alice rooms join '!roomid:matrix.localhost'
cargo run -- --profile alice rooms join '#rust-playground:matrix.localhost'
cargo run -- --profile alice rooms join '!id:other.server' --via other.server
```

### Leaving rooms and rejecting invitations

```bash
# Leave a joined room, or reject an invitation (same command)
cargo run -- --profile alice rooms leave '!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg'  # room v12
cargo run -- --profile alice rooms leave '!opaque:matrix.localhost'                      # legacy

# The room replaced an older one: leave the whole upgrade chain
cargo run -- --profile alice rooms leave '!new' --include-predecessors
```

Only room IDs are accepted, not aliases. They are parsed with ruma's
`RoomId` and kept exactly as typed: no server name is added or removed.

`login --homeserver` defaults to `http://localhost:8008`.

Logs go to stderr. By default only this app's warnings are shown. Set
`RUST_LOG=info` (or `debug`) for lifecycle logs.

### Messages

```bash
# One page of history, oldest first (default 20 events, at most 100)
cargo run -- --profile alice messages history --room '!roomid:matrix.localhost'
# Older messages: pass the "Next page token" printed by the previous call
cargo run -- --profile alice messages history --room '!roomid' --limit 50 --from 't47429-...'
cargo run -- --profile alice messages history --room '!roomid' --event-ids

# Send plain text, exactly as given (line breaks included); sent once, never retried
cargo run -- --profile alice messages send --room '!roomid' --body 'Hello Bob!'

# Print new messages as they arrive, until Ctrl+C (run `sync once` first)
cargo run -- --profile alice messages watch --room '!roomid'
```

Only joined rooms can be read or written. Message text from others is
filtered before printing: control characters, including terminal escape
sequences, and bidirectional overrides are replaced with `�`. Messages the
device cannot decrypt show as `[unable to decrypt]`. A failed send says
whether the message was rejected, not sent, or **may** have been sent; in
the last case, check the history before sending it again.

## Data layout

Under the platform data directory (`~/.local/share/matrix-chat` on Linux):

```text
profiles/<profile>/session.json   # 0600: homeserver URL, store path, store passphrase, Matrix session
profiles/<profile>/sdk-store/     # SQLite stores, encrypted with the passphrase
profiles/<profile>/lock           # advisory lock, held by every command that writes
```

Directories are created with mode 0700. `session.json` is written atomically
(a temp file, fsync, then rename). Each profile has its own device, store and
randomly generated 256-bit store passphrase.

## How synchronization works

The SDK does the Matrix work: it sends `/sync`, processes each response
into its SQLite store (rooms, membership, room state, encryption keys) and
retries failed requests. The application decides where to start and records
how far it got.

- **Checkpoint.** `session.json` has a `sync_token` field: the `next_batch`
  of the last response the SDK processed successfully. Phase 1 files have
  no such field and load as "never synced" (`#[serde(default)]`). The token
  is written with the same atomic write as the rest of the file, only after
  a successful sync. A failed sync, or a failed write, leaves the previous
  token in place.
- **`sync once`** restores the client, reads the checkpoint, and calls
  `Client::sync_once` with that token. With no checkpoint (or `--initial`)
  it sends no token, which is an initial sync. The server timeout is 0, so
  the command returns at once instead of long-polling. Then it saves the
  new checkpoint and prints a summary.
- **`sync watch`** starts `Client::sync_with_result_callback` from the
  checkpoint (30 s long-polls). After each response, the callback saves the
  checkpoint and, if the response touched any room, compares the room list
  with the previous one and prints what changed. An empty response prints
  nothing. If the checkpoint cannot be saved, syncing stops with an error.
- **Retries.** The SDK retries network errors, 429s and 5xxs with
  exponential backoff (0.5 s, 1 s, 2 s and so on, at most 60 s between
  tries). One-shot commands allow 2 retries. `sync watch` allows 10, which
  covers an outage of about three minutes. When the retries run out, the
  error is printed and the process exits non-zero. The app has no retry
  loop of its own.
- **Stopping.** On Ctrl+C the sync future is dropped. That cancels the
  in-flight long-poll; the app spawns no tasks. A checkpoint write contains
  no `await`, so cancelling can't cut one off halfway.
- **Resuming.** The next `sync once` or `sync watch` starts from the saved
  checkpoint, so it does not repeat the initial sync.

The SDK store and `session.json` are separate files. They are not updated
together atomically. If the process dies after the SDK stored a response
but before the checkpoint was written, the next run sends the older token
and gets some events again. The SDK handles events it has already seen;
the app does not claim exactly-once delivery.

**One process per profile.** `login`, `logout`, `sync once`, `sync watch`,
`rooms join`, `rooms leave` and the `messages` commands take an exclusive
lock on `profiles/<profile>/lock`, so a second writer fails with "profile
is in use". `rooms list`, `rooms show` and `whoami` only read, so they
still work while `sync watch` runs (see
[known limitations](docs/known-limitations.md) about sharing the SDK store).
Profiles do not share anything, so Alice and Bob can sync at the same time.

## How leaving works

`rooms leave` takes the profile lock, restores the session, and then:

1. **Checks local state.** The room must be known locally, which takes a
   previous sync. It must be `joined` or `invited`:
   - `left`: refused, and nothing is sent. This check matters because
     `Room::leave` returns `Ok` without sending anything for a left or
     banned room, so success would otherwise be reported falsely.
   - `banned`: refused. `/sync` lists such a room under `leave` and the
     SDK marks it `Left`, so the app reads the user's own member event to
     tell a ban from a leave.
   - `knocked`: refused, because withdrawing a knock is out of scope.
2. **Looks at predecessors.** See below.
3. **Calls `Room::leave()`.** The SDK sends `POST /rooms/{id}/leave`, then
   marks the room `Left` in its store. For an invitation it also calls
   `Room::forget()`, which sends `/forget` and deletes the room from the
   store. A forget failure is only logged by the SDK.
4. **Runs one incremental sync** from the saved checkpoint, then reads the
   room again.
5. **Reports four things separately:**
   - the leave result (`left` or `invitation rejected`);
   - whether the sync worked;
   - the local state afterwards (`left`, or not kept locally);
   - each predecessor's state.

   If the sync fails after a successful leave, the command reports
   "Leave operation: successful / Synchronization: failed" and exits 0,
   like `rooms join`.

**Local state is not the same as the leave result.** A room missing from
local state after leaving is not treated as a failure. Missing can mean
the SDK forgot an invitation, or the server forgot the room. The room is
never re-added by hand. Synapse delivers the user's own leave event in the
next incremental sync. In testing, a rejected invitation was therefore
forgotten by the SDK and then recorded again as `left` by the follow-up
sync. The command prints this case explicitly.

### Predecessor rooms (SDK semantics)

`Room::leave()` follows the chain of `predecessor` fields in each room's
`m.room.create` event, through rooms the client knows locally. It stops at
the first room it does not know. It leaves every room in the chain that
is joined, invited or knocked, up to 5 at a time. It returns an error only
if the selected room fails; a failure on a predecessor is only logged as
a warning. It never follows successors, so leaving an old, tombstoned room
leaves only that room (tested).

The `predecessor` field is set by whoever created the newer room, and the
SDK does not check it. In testing, Bob created a room whose create event
named "P25 Victim", a room Alice had joined, as its predecessor, and
invited Alice. Rejecting that invitation through `Room::leave()` also
removed Alice from "P25 Victim". So the app:

- works out the chain the same way before calling the SDK;
- marks each predecessor as confirmed only if its own
  `m.room.tombstone` points back at the next room in the chain;
- refuses, and lists the affected rooms, when any predecessor would be
  left, unless `--include-predecessors` is given;
- after the leave, reports each predecessor's local state, because the
  SDK does not report a failed predecessor;
- refuses a cyclic chain. The SDK's loop has no cycle check and would not
  terminate.

The app does not send its own `/leave` request to get around this.

## Integration tests (live Synapse)

The tests in `tests/live_homeserver.rs` run against a real homeserver.
They are marked `#[ignore]`, so a plain `cargo test` lists them as ignored
rather than passing them silently. To run them, give two accounts:

```bash
MATRIX_HOMESERVER=http://localhost:8008 \
MATRIX_USERNAME=alice MATRIX_PASSWORD=... \
MATRIX_SECOND_USERNAME=bob MATRIX_SECOND_PASSWORD=... \
    cargo test --test live_homeserver -- --ignored --test-threads=1
```

Run explicitly without these variables, they fail with a message instead
of skipping. They never touch your real profiles: each test uses a
temporary data directory and fresh devices, which it logs out at the end.

- `login_restore_logout`: login, restore in a new client, `/whoami`,
  `whoami` report, logout and cleanup.
- `wrong_password_leaves_no_session`: a failed login leaves nothing on
  disk.
- `two_users_rooms_and_messages`: initial and incremental sync, session
  restoration with its checkpoint, invitations and room listing, rejecting
  an invitation, joining, paginated history, decrypted history in an
  encrypted room, sending, live receive of an encrypted message (exactly
  once, with nothing replayed from before the checkpoint), leaving, and
  refusing to leave twice. The second account sets the scene through the
  SDK directly (creating rooms, inviting, sending). The rooms remain on
  the server afterwards, left by both users.

Synapse rate-limits logins (by default a burst of 5, then about one every
5 minutes). One run logs in 4 times; back-to-back runs wait for 429
responses to clear.

## Known limitations

Development only. The main points:

- The access token and store passphrase are in a plain JSON file,
  protected only by file permissions. The password is not zeroized.
- `RUST_LOG=trace` turns on the SDK's own very detailed logging. Don't
  share trace logs. Sync tokens are always removed from logs.
- Delivery from `messages watch` is at least once. Sending is one attempt,
  never retried. There is no message cache, send queue or device
  verification.
- **Encryption state is often `unknown`** in `rooms list`. `rooms show`
  asks the homeserver for a joined room.

The full list is in [docs/known-limitations.md](docs/known-limitations.md),
and security notes are in [docs/security-review.md](docs/security-review.md).

### Notes from earlier manual testing

- **Tested outage (Phase 2).** Docker was not available, so the outage
  was simulated with a TCP proxy that was stopped and restarted.
  `sync watch` rode out a 20-second outage through SDK retries, then
  received an invitation sent during the outage. With the homeserver down,
  `sync once` fails in about a second with "homeserver ... is unreachable".
- **Tested outage (Phase 2.5).** Alice's homeserver URL was pointed first
  at a closed port, where the leave failed with "unreachable" and the
  server still showed `join`. It was then pointed at a proxy that failed
  `/sync` once the leave was through, which produced "Leave operation:
  successful / Synchronization: failed".
- **Not tested live:** rate limiting on leave or send (it maps to
  "rate-limiting requests" after the SDK's own retries), and cyclic
  predecessor chains (a single Synapse assigns room IDs itself).
