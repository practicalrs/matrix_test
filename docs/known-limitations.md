# Known limitations

Limitations of `matrix-chat` as of Phase 3.1. Most are deliberate scope
limits for a development client; the rest are recorded here so later
phases can decide on them.

## Scope

- **No TUI or GUI.** Command-line only. `sync watch` and `messages watch`
  stream text.
- **Text messages only.** There is no sending or displaying of images,
  files, reactions, edits, threads, read receipts or typing notifications.
  Received non-text messages show as `[unsupported message type]`.
- **No room creation, invitations, aliases or room settings.** Only list,
  show, join and leave.
- **No complete device verification workflow.** No cross-signing setup,
  no interactive verification, no key backup or recovery. Encrypted
  messages from before this device existed cannot be decrypted
  (`[unable to decrypt]`).
- **No federation test environment.** The single local Synapse is the
  only homeserver tested. `--via` and remote joins are untested.

## Messaging and synchronization

- **No persistent application-level message cache.** History is fetched
  from the server on every `messages history`.
- **No independent application-level send queue.** `messages send` makes
  one attempt through `Room::send`, with retries disabled. An uncertain
  failure is reported and never retried automatically. The SDK's
  `RoomSendQueue` is not used.
- **No guaranteed exactly-once message processing.** `messages watch`
  delivers at least once: messages printed but not yet checkpointed before
  a crash or Ctrl+C are printed again next time. There is no
  deduplication store.
- **No custom synchronization recovery supervisor.** The SDK retries
  transient failures (2 retries for one-shot commands, 10 for watch
  commands, about 3 minutes). After that, the command exits with an error,
  and restarting it resumes from the checkpoint.
- **Timeline gaps are reported, not filled.** A `limited` sync prints a
  notice; the missing messages can be read with `messages history`.
- **Connection status is coarse.** The SDK does not report retries, so
  there is no "reconnecting" state.
- **Room changes are found by comparing snapshots** (ID, name, membership,
  encryption). Other state changes are not reported. Each snapshot reads
  every room's display name, which is fine for a development account but
  grows linearly with the room count.
- **Encryption state is often `unknown`** in `rooms list`, until
  `rooms show` asks the server.

## Persistence and concurrency

- **Secrets in a plain file.** The access token and store passphrase are
  in `session.json` (0600). See [security-review.md](security-review.md).
- **One writer per profile.** A second writer fails with "profile is in
  use". Read-only commands run alongside a writer and share its SQLite
  stores. The SDK's cross-process crypto-store lock is not enabled, so
  this setup is not one the SDK documents as supported.
- **The checkpoint and the SDK store are not updated atomically
  together.** A crash between them makes the next sync replay a response.
  The SDK processes it again, and `messages watch` may print some messages
  twice.
- **Moving the data directory breaks profiles.** `session.json` stores
  the absolute SDK store path.
- **Temporary session files from crashed processes** (`.session.json.tmp-<pid>`,
  containing secrets) are only removed by a later process with the same PID.
- **A corrupt `session.json` needs manual cleanup.** Delete the profile
  directory and log in again. The old device stays on the server.
- **A failed remote logout keeps local data** (for example when the token
  was already revoked). Delete `profiles/<profile>/` by hand.
- **Refresh tokens** are not requested; a rotated token would not be
  saved.

## Process and signals

- **Ctrl+C in one-shot commands** kills the process (default SIGINT).
  All file writes are atomic, but a join, leave or send in flight has an
  unknown outcome.
- **A second Ctrl+C during watch shutdown is ignored**: tokio's handler
  stays installed. Shutdown takes well under a second.
- **SDK encryption setup can outlive restoration.** Commands wait at most
  10 s for it, then continue, and may exit while it still runs.

## Leaving rooms

- **A forged predecessor blocks a plain rejection.** `Room::leave` always
  walks the `predecessor` chain. The app refuses rather than leave a room
  the user did not choose (`--include-predecessors` overrides this).
- **The SDK treats `M_FORBIDDEN` on `/leave` as already left.** If the
  server still considers the user a member, the follow-up sync shows it
  (`LeaveNotConfirmed`). A server that sends nothing cannot be detected.

## Testing

- **Live tests share accounts.** They use temporary profiles and fresh
  devices, but run against real accounts on the local Synapse. Rooms they
  create remain on the server (left by both users). A test that fails
  partway leaves its devices.
- **Login rate limits.** Synapse's defaults allow a burst of 5 logins,
  then about one every 5 minutes. Repeated live runs wait out 429
  responses.
- **Not exercised live:** rate limiting on leave or send, cyclic
  predecessor chains (a single Synapse cannot create one), network failure
  during send (the uncertain path is unit-tested only), and Ctrl+C timing.

### Notes from earlier manual testing

- **Tested outage (Phase 2).** Docker was not available, so the outage was
  simulated with a TCP proxy that was stopped and restarted. `sync watch`
  rode out a 20-second outage through SDK retries, then received an
  invitation sent during the outage. With the homeserver down, `sync once`
  fails in about a second with "homeserver ... is unreachable".
- **Tested outage (Phase 2.5).** Alice's homeserver URL was pointed first
  at a closed port, where the leave failed with "unreachable" and the
  server still showed `join`. It was then pointed at a proxy that failed
  `/sync` once the leave was through, which produced "Leave operation:
  successful / Synchronization: failed".
