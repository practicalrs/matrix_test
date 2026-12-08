# matrix-chat

A small headless Matrix client in Rust, built on `matrix-sdk` 0.20.

- Phase 1 (`doc/phase1.md`): password login, a persistent encrypted SQLite
  store, restoring the session after a restart, and logout.
- Phase 2 (`doc/phase2.md`): synchronization with a saved checkpoint, room
  discovery (joined, invited and left rooms), and joining rooms.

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

`--homeserver` defaults to `http://localhost:8008`. `--profile` defaults to
`default`. `--data-dir DIR` overrides the data directory.

Logs go to stderr. By default only this app's warnings are shown. Set
`RUST_LOG=info` (or `debug`) for lifecycle logs.

## Data layout

Under the platform data directory (`~/.local/share/matrix-chat` on Linux):

```text
profiles/<profile>/session.json   # 0600: homeserver URL, store path, store passphrase, Matrix session
profiles/<profile>/sdk-store/     # SQLite stores, encrypted with the passphrase
profiles/<profile>/lock           # advisory lock, held by sync/join/logout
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

**One process per profile.** `sync once`, `sync watch`, `rooms join` and
`logout` take an exclusive lock on `profiles/<profile>/lock`, so a second
writer fails with "profile is in use". `rooms list` and `rooms show` only
read, so they still work while `sync watch` runs. Profiles do not share
anything, so Alice and Bob can sync at the same time.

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
