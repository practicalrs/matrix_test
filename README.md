# matrix-chat

A small Matrix client in Rust, built on `matrix-sdk` 0.20. Phase 1 covers
password login, a persistent encrypted SQLite store, restoring the session
after a restart, and logout. There is no chat UI yet (see `doc/phase1.md`).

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

`--homeserver` defaults to `http://localhost:8008`. `--profile` defaults to
`default`. `--data-dir DIR` overrides the data directory.

Logs go to stderr. By default only this app's warnings are shown. Set
`RUST_LOG=info` (or `debug`) for lifecycle logs.

## Data layout

Under the platform data directory (`~/.local/share/matrix-chat` on Linux):

```text
profiles/<profile>/session.json   # 0600: homeserver URL, store path, store passphrase, Matrix session
profiles/<profile>/sdk-store/     # SQLite stores, encrypted with the passphrase
```

Directories are created with mode 0700. `session.json` is written atomically
(a temp file, fsync, then rename). Each profile has its own device, store and
randomly generated 256-bit store passphrase.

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
