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
`libsqlite3-dev` is needed. The examples below use `cargo run --`; the
built binary `target/debug/matrix-chat` takes the same arguments.

## Local homeserver

`docker compose up -d` starts Synapse on `http://localhost:8008` with server
name `matrix.localhost`. The homeserver URL and the server name are different
things: `--homeserver` takes the URL, and `--user` takes either a localpart
(`alice`) or a full user ID (`@alice:matrix.localhost`).

Create users with Synapse's own tool:

```bash
docker compose exec synapse register_new_matrix_user http://localhost:8008 -c /data/homeserver.yaml
```

## Profiles, data and logs

Every command takes `--profile NAME` (default `default`). A profile is one
logged-in device with its own session file, SDK store and sync checkpoint.
Profiles share nothing, so `alice` and `bob` can run side by side. A
profile name may contain ASCII letters, digits, `-` and `_` (at most 64
characters).

Data lives under the platform data directory (`~/.local/share/matrix-chat`
on Linux), or under `--data-dir DIR` if given:

```text
profiles/<profile>/session.json   # 0600: homeserver URL, store path, store passphrase, Matrix session, sync checkpoint
profiles/<profile>/sdk-store/     # SQLite stores, encrypted with the passphrase
profiles/<profile>/lock           # advisory lock, held by every command that writes
```

Directories are created with mode 0700. `session.json` is written
atomically (a temp file, fsync, then rename). Each profile has its own
device, store and randomly generated 256-bit store passphrase.

**One process per profile.** Commands that write (see the table below)
take an exclusive lock on `profiles/<profile>/lock`, so a second writer
fails with "profile is in use". Read-only commands still work while
`sync watch` runs (see [known limitations](docs/known-limitations.md)
about sharing the SDK store).

**Logs** go to stderr. By default only this app's warnings are shown. Set
`RUST_LOG=info` (or `debug`) for lifecycle logs with room IDs, event IDs
and durations. Sync tokens, passwords, access tokens and message text are
never logged.

## Command reference

`matrix-chat [--profile NAME] [--data-dir DIR] <command>`. `--help` works
on every command and subcommand.

| Command | Options | Lock | Contacts the server |
|---|---|---|---|
| `login` | `--user USER` (required), `--homeserver URL` (default `http://localhost:8008`) | yes | yes |
| `whoami` | — | no | yes (`/account/whoami`) |
| `logout` | — | yes | yes |
| `sync once` | `--initial`: ignore the checkpoint | yes | yes |
| `sync watch` | — | yes | yes, until Ctrl+C |
| `rooms list` | `--state all\|joined\|invited\|left` (default `all`) | no | no, local state only |
| `rooms show ROOM_ID` | — | no | only for a joined room whose encryption state is unknown |
| `rooms join ROOM` | `ROOM` is a room ID or alias; `--via SERVER` (repeatable) | yes | yes, then one sync |
| `rooms leave ROOM_ID` | `--include-predecessors` | yes | yes, then one sync |
| `messages history` | `--room ROOM_ID` (required), `--limit 1-100` (default 20), `--from TOKEN`, `--event-ids` | yes | yes |
| `messages send` | `--room ROOM_ID`, `--body TEXT` (both required) | yes | yes, one attempt |
| `messages watch` | `--room ROOM_ID` (required), `--event-ids` | yes | yes, until Ctrl+C |

Room IDs may be legacy (`!opaque:matrix.localhost`) or room version 12
(`!opaque`). They are parsed with Ruma and kept exactly as typed. Only
`rooms join` accepts an alias (`#name:server`). Every argument is validated
before anything runs; invalid input is a usage error.

**Exit codes:**

| Code | Meaning |
|---|---|
| 0 | Success. Also when `sync watch` or `messages watch` is stopped with Ctrl+C, and when `rooms join` or `rooms leave` succeeded but its follow-up sync failed (a warning is printed). |
| 1 | The command failed. The error and its causes are printed to stderr. |
| 2 | Invalid arguments (usage error from the argument parser). |

## Usage

### Authentication

```bash
# Log in (the password is prompted for and never echoed or stored)
cargo run -- --profile alice login --homeserver http://localhost:8008 --user alice
cargo run -- --profile bob   login --user @bob:matrix.localhost

# Restore the saved session, in a new process, and check the token with the server
cargo run -- --profile alice whoami

# Log out on the server and delete the profile's local data
cargo run -- --profile alice logout
```

The password is asked for only after the homeserver has answered. A failed
login leaves nothing behind: no session file, no store, and the new device
is logged out. `login` refuses a profile that is already logged in. If the
server-side logout fails, local data is kept.

### Synchronization

```bash
# One sync: initial the first time, then incremental from the saved checkpoint
cargo run -- --profile alice sync once
cargo run -- --profile alice sync once --initial   # ignore the checkpoint

# Sync continuously; prints room changes (not messages). Stop with Ctrl+C.
cargo run -- --profile alice sync watch
```

### Rooms

```bash
# Rooms from local state (run `sync once` first to refresh)
cargo run -- --profile alice rooms list                  # --state all (default)
cargo run -- --profile alice rooms list --state joined   # joined | invited | left
cargo run -- --profile alice rooms show '!roomid:matrix.localhost'

# Join by ID or alias; also accepts a pending invitation
cargo run -- --profile alice rooms join '!roomid:matrix.localhost'
cargo run -- --profile alice rooms join '#rust-playground:matrix.localhost'
cargo run -- --profile alice rooms join '!id:other.server' --via other.server
```

`rooms list` shows the encryption state the SDK has seen, which is often
`unknown` for unencrypted rooms. `rooms show` asks the server for a joined
room.

### Leaving rooms and rejecting invitations

```bash
# Leave a joined room, or reject an invitation (same command)
cargo run -- --profile alice rooms leave '!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg'  # room v12
cargo run -- --profile alice rooms leave '!opaque:matrix.localhost'                      # legacy

# The room replaced an older one: leave the whole upgrade chain
cargo run -- --profile alice rooms leave '!new' --include-predecessors
```

The room must be known locally (sync first) and `joined` or `invited`. A
room that is already left, banned or knocked is refused without sending
anything. If the SDK would also leave older rooms in the upgrade chain,
the command lists them and refuses unless `--include-predecessors` is
given.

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
cargo run -- --profile alice messages watch --room '!roomid' --event-ids
```

Only joined rooms can be read or written. Message text from others is
filtered before printing: control characters, including terminal escape
sequences, and bidirectional overrides are replaced with `�`. Messages the
device cannot decrypt show as `[unable to decrypt]`. A failed send says
whether the message was rejected, not sent, or **may** have been sent; in
the last case, check the history before sending it again.

## How it works

The SDK does the Matrix work: it sends requests, stores rooms, state and
keys in its SQLite store, encrypts and decrypts, and retries failed
requests. The application decides where to start, when progress is
recorded, and what to report. In short:

- **Sync checkpoint.** `session.json` stores the `next_batch` token of the
  last fully processed response. It is written atomically, and only after
  success. `sync once` and `sync watch` resume from it, so the initial
  sync is not repeated. The SDK store and the checkpoint are not updated
  together, so after a crash some events can be processed twice.
- **Retries.** The SDK retries network errors, 429s and 5xxs with
  exponential backoff: 2 retries for one-shot commands, 10 (about three
  minutes) for `sync watch` and `messages watch`. After that the command
  exits with an error. The app has no retry loop of its own.
- **Stopping.** Ctrl+C cancels the in-flight long-poll. A checkpoint write
  is never cut off halfway.
- **Leaving.** Local state is checked before anything is sent, and the
  SDK's upgrade-chain walk is predicted so the user can be warned. A
  follow-up sync then shows the result. The leave result, sync result and
  local state are reported separately.
- **Messages.** History is read from the server page by page and never
  cached. `messages watch` delivers each message at least once: the
  checkpoint moves only after the messages of a response are printed.
  Sending is a single attempt.

Details, diagrams and crash behavior are in
[docs/architecture.md](docs/architecture.md). The split between
application, SDK and protocol is in
[docs/sdk-responsibilities.md](docs/sdk-responsibilities.md).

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
  share trace logs.
- Delivery from `messages watch` is at least once. Sending is one attempt,
  never retried. There is no message cache, send queue or device
  verification.
- Text messages only; no room creation, invitations or room settings.

The full list, including notes from earlier manual outage testing, is in
[docs/known-limitations.md](docs/known-limitations.md). Security notes are
in [docs/security-review.md](docs/security-review.md).
