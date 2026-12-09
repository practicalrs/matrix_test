# Security review (Phase 3.1)

This is a lightweight review of the application code, done as part of
Phase 3.1. It is **not** a security audit, and `matrix-chat` is a
development client: do not use it to protect real secrets. The review
does not cover the SDK's cryptography or Synapse.

## Credentials and session data

| Item | Handling | Assessment |
|---|---|---|
| Password | Prompted without echo (`rpassword`), never a CLI argument, never stored or logged. Held in a `String`. | OK. Limitation: not zeroized after use. |
| Access token, refresh token | Stored only in `session.json` (`MatrixSession`). `PersistedClientSession`'s `Debug` prints `<redacted>`. They never appear in errors (a fixture test checks the error chain). | OK. Limitation: a plain JSON file protected only by file permissions. |
| Store passphrase | 32 random bytes from the CSPRNG, hex-encoded. `StorePassphrase` has no `Display`, `Clone` or `Serialize`; its `Debug` redacts. Only `matrix::session` serializes it. | OK. Same plain-file limitation. |
| Sync token | `SyncToken` has a redacted `Debug` and no `Display`. `since=` values are removed from SDK error chains and from **every** log line (`RedactingStderr`). | OK. |
| File permissions | Directories 0700 (created and re-chmodded), `session.json` and its temporary file 0600 (`create_new`), lock file 0600. A warning is logged if `session.json` is accessible by others. | OK on Unix. On other platforms there are no permission checks. |
| Concurrent writers | Profile lock for login (**fixed in 3.1**), sync, join, leave, history, send and logout. | OK. Read-only commands share the stores with a running writer: see limitations. |
| Stale temporary files | A `.session.json.tmp-<pid>` left by a crash contains secrets. The same process removes its own stale file before writing (**fixed in 3.1**); files from other PIDs are not swept up. | Limitation. |

## Input handling

| Input | Validation |
|---|---|
| `--profile` | `ProfileName`: ASCII letters, digits, `-` and `_`, 1 to 64 characters, so no path traversal (tests cover `..`, `/`, `\`, NUL). |
| `--data-dir` | Taken as given (the user's own choice). |
| `--homeserver` | `HomeserverUrl`: http(s) only, with a host, no credentials, query or fragment. A warning for plain HTTP to a non-local host. |
| `--user` | `LoginIdentifier`: a localpart without whitespace, control characters or `:`, or a full Ruma `UserId`. |
| Room IDs and aliases, `--via` | Ruma `OwnedRoomId`, `OwnedRoomOrAliasId`, `OwnedServerName`, kept exactly as typed. |
| `--body` | `MessageBody`: not empty or blank, at most 32 KiB JSON-encoded, never altered. |
| `--from`, `--limit` | Opaque printable-ASCII token (at most 4096 bytes); limit 1 to 100. |
| `session.json` | Version checked first; typed deserialization (an invalid URL is rejected without echoing secrets); the sync token is validated before use. The store path from the file is never deleted unless it is the profile's own store. |

## Terminal output

Remote text (room names, sender IDs, message bodies, event IDs, tokens)
is printed through `printable` or `printable_multiline`. These replace
control characters (C0, DEL and C1, which covers ESC, CSI and OSC) and the
bidirectional overrides and isolates (U+202A–U+202E, U+2066–U+2069) with
U+FFFD. Message bodies keep `\n` and `\t`; `\r` is replaced. Continuation
lines of multi-line messages are indented under their column.

**Fixed in 3.1:** error output was not filtered. Server-provided reasons
(`JoinRejected`, `MessageRejected`, `HistoryForbidden`) and SDK error
sources, which can contain response text and text relayed from remote
servers, were printed as they were. `main` now prints
`commands::error_report`, and warnings use `error_chain`. Both go through
`printable_multiline`. A unit test sends ESC, OSC and BEL through both.

Log output (stderr, `tracing-subscriber` 0.3.23) escapes ANSI sequences
in field values. That is the upstream fix for RUSTSEC-2025-0055 (0.3.20 or
later).

Not filtered, by design: zero-width characters and the implicit
direction marks (U+200E, U+200F, U+061C). They occur in legitimate
right-to-left text and cannot rewrite the terminal. Wide characters can
misalign table columns, which is only cosmetic.

## Logging

- The default filter is `matrix_chat=warn`. `RUST_LOG` overrides it.
- Never logged: passwords, access tokens, store passphrases, session
  serialization, encryption keys, ciphertext (malformed events log only
  their event ID), and message bodies at any level (`MessageBody`'s
  `Debug` shows only the length).
- Logged at INFO: profile, user ID, device ID, room ID, event ID,
  transaction ID and operation durations.
- `RUST_LOG=trace` (or `debug` for the SDK's crates) enables the SDK's own
  logs, which this application does not control. Sync tokens are still
  redacted. Treat such logs as sensitive.

## Process-level exposure

- `messages send --body TEXT` puts the message in the process list and
  the shell history.
- `--profile` names and room IDs appear in the process list.

## Dependencies

Direct dependencies: `clap`, `directories`, `matrix-sdk` (with
`bundled-sqlite`), `rand`, `rpassword`, `serde`, `serde_json`,
`thiserror`, `tokio`, `tracing`, `tracing-subscriber`, `url`; and
`tempfile` for development only. All are used; none is redundant.

`cargo audit` (Phase 3.1, 432 crates): **no vulnerabilities**, 5
warnings:

| Crate | Status | Path | Recommendation |
|---|---|---|---|
| `chrono` 0.4.45 | unmaintained (RUSTSEC-2026-0543) | transitive (SDK) | follow the SDK's upgrades |
| `derivative` 2.2.0 | unmaintained (RUSTSEC-2024-0388) | transitive (SDK) | follow the SDK's upgrades |
| `serde`, `serde_core`, `serde_derive` 1.0.229 | yanked | **direct** | review the changelog, then `cargo update -p serde` in a separate change |

As the phase requires, no dependency was upgraded in Phase 3.1.

## Remaining limitations

1. Secrets are in a plain JSON file, protected only by file permissions.
   `matrix::session` is the only code to replace for an OS keyring.
2. The password is not zeroized.
3. Read-only commands (`rooms list`, `rooms show`, `whoami`) may run SDK
   crypto initialization against stores that a running `sync watch` is
   writing. The SDK's cross-process store lock is not enabled.
4. A failed login or a test that fails partway can leave a device on the
   server.
5. Device verification and cross-signing are not implemented. Encrypted
   messages are decrypted without verifying the sender's device, and
   messages are encrypted to unverified devices (the SDK's defaults).
6. No security guarantees are claimed beyond the checks listed here.
