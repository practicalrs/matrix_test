# matrix-chat

A small headless Matrix client in Rust, built on `matrix-sdk` 0.20.

- Phase 1 (`doc/phase1.md`): password login, a persistent encrypted SQLite
  store, restoring the session after a restart, and logout.
- Phase 2 (`doc/phase2.md`): synchronization with a saved checkpoint, room
  discovery (joined, invited and left rooms), and joining rooms.
- Phase 2.5 (`doc/phase2.5.md`): leaving rooms and rejecting invitations.

There is no chat UI, and message contents are never shown.

## Build

```bash
cargo build            # binary: target/debug/matrix-chat
cargo test             # unit tests (live tests skip themselves)
```

SQLite is compiled in (`matrix-sdk/bundled-sqlite`), so no system
`libsqlite3-dev` is needed.

## Local homeserver

`docker compose up -d` starts Synapse on `http://localhost:8008` with server
name `matrix.localhost`. The homeserver URL and the server name are different
things: `--homeserver` takes the URL, and `--user` takes either a localpart
(`alice`) or a full user ID (`@alice:matrix.localhost`).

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

`--homeserver` defaults to `http://localhost:8008`. `--profile` defaults to
`default`. `--data-dir DIR` overrides the data directory.

Logs go to stderr. By default only this app's warnings are shown. Set
`RUST_LOG=info` (or `debug`) for lifecycle logs.

## Data layout

Under the platform data directory (`~/.local/share/matrix-chat` on Linux):

```text
profiles/<profile>/session.json   # 0600: homeserver URL, store path, store passphrase, Matrix session
profiles/<profile>/sdk-store/     # SQLite stores, encrypted with the passphrase
profiles/<profile>/lock           # advisory lock, held by sync/join/leave/logout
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

**One process per profile.** `sync once`, `sync watch`, `rooms join`,
`rooms leave` and `logout` take an exclusive lock on `profiles/<profile>/lock`, so a second
writer fails with "profile is in use". `rooms list` and `rooms show` only
read, so they still work while `sync watch` runs. Profiles do not share
anything, so Alice and Bob can sync at the same time.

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

## Optional live tests

```bash
MATRIX_HOMESERVER=http://localhost:8008 MATRIX_USERNAME=alice MATRIX_PASSWORD=... \
    cargo test --test live_homeserver
```

These tests log in with the given account (creating and then removing a
device), restore the session from disk, check it against `/whoami`, log out,
and check that a wrong password leaves no session behind.

## Known limitations (development only)

- The access token and store passphrase are kept in a plain JSON file,
  protected only by file permissions. The code that stores them is
  isolated in `src/matrix/session.rs` so it can be replaced by an OS keyring.
- The password is held in an ordinary `String` and is not zeroed after use.
- `RUST_LOG=trace` turns on the SDK's own very detailed logging, which this
  app does not control. Don't share trace logs.
- Refresh tokens are not requested, so a token that changes is never written
  back to disk.
- If the server-side logout fails (for example, the token was already
  revoked), local data is kept. Delete `profiles/<profile>/` by hand to
  discard it.
- **Encryption state is often `unknown`.** The SDK only marks a room
  encrypted or unencrypted once it has seen the room's encryption state, and
  plain sync never confirms "not encrypted". `rooms list` shows only local
  state, so unencrypted rooms usually show `unknown` there. For a joined
  room, `rooms show` asks the homeserver through
  `Room::latest_encryption_state` and saves the answer. Right after
  `rooms join` the state may still be `unknown`; `rooms show` resolves it.
- **Connection status is coarse.** During retries the SDK reports nothing,
  so `sync watch` can't say "reconnecting". It prints `Connected` after the
  first successful response and `Disconnected` when it gives up.
- **Changes are found by comparing room lists.** After each response that
  touches a room, `sync watch` compares the room list (ID, name, membership,
  encryption) with the previous one. Changes that don't affect these
  fields are not reported.
- **Sync tokens are removed from logs and errors.** Every log line, the
  SDK's own HTTP logs included, has the `since=` value replaced with
  `<redacted>`. `RUST_LOG=trace` may still show other SDK internals.
- **Tested outage.** Docker was not available here, so the outage was
  simulated with a TCP proxy that was stopped and restarted. `sync watch`
  rode out a 20-second outage through SDK retries, then received an
  invitation sent during the outage. With the homeserver down, `sync once`
  fails in about a second with "homeserver ... is unreachable".
- **A forged predecessor blocks a plain rejection.** The app can't reject
  such an invitation without also leaving the claimed predecessor, because
  `Room::leave()` always walks the chain. Leave the predecessor first and
  then reject the invitation, or accept that both are left with
  `--include-predecessors`.
- **The SDK treats `M_FORBIDDEN` on `/leave` as "already left".** It marks
  the room left locally and returns `Ok`. If the server still considers
  the user a member, local state is wrong until a sync reports otherwise.
  When the follow-up sync brings back the old membership, the command
  fails with "still `joined`". A server that sends nothing for the room
  can't be detected.
- **Some cases were not tested live.** Rate limiting maps to "rate-limiting
  requests" after the SDK's own retries. A cyclic predecessor chain can't
  be created on a single Synapse, because room IDs are assigned by the
  server. These cases are handled in code but were not exercised.
- **Tested outage (Phase 2.5).** Docker was not accessible here. Alice's
  homeserver URL was pointed first at a closed port, where the leave failed
  with "unreachable" and the server still showed `join`. It was then
  pointed at a proxy that failed `/sync` once the leave was through, which
  produced "Leave operation: successful / Synchronization: failed".
