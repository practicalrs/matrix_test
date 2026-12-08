# Matrix Rust Client — Phase 1 Implementation Brief

## 1. Project objective

Build the initial foundation of a Matrix client in Rust.

The application should connect to an existing Matrix homeserver, authenticate a user, persist the Matrix session and SDK storage, and restore that session after the application restarts.

This is Phase 1 of a larger project to build a simple Matrix chat client.

The focus of this phase is:
- Rust project structure.
- Tokio and asynchronous application design.
- Matrix SDK integration.
- Authentication.
- Persistent sessions.
- SQLite storage.
- Error handling and logging.

Do not implement the actual chat UI or message exchange yet.

## 2. Existing environment

A local Synapse homeserver is already running using Docker Compose.

Connection details:

| Property | Value |
|---|---|
| Homeserver URL | `http://localhost:8008` |
| Matrix server name | `matrix.localhost` |
| Alice | `@alice:matrix.localhost` |
| Bob | `@bob:matrix.localhost` |
| Protocol | Matrix Client-Server API |
| Server implementation | Synapse |
| Database | PostgreSQL |

The application must accept a configurable homeserver URL. Use `http://localhost:8008` as the development default.

The server name and homeserver URL are different concepts. Do not construct Matrix user IDs by assuming the URL hostname is the server name.

This is a local development environment. Do not treat plain HTTP as suitable for communication over untrusted networks.

## 3. Technology choices

Use:

- Rust, stable toolchain.
- Tokio for asynchronous execution.
- `matrix-sdk` version `0.20.x`.
- SQLite storage provided by the Matrix SDK.
- Clap for CLI argument parsing.
- Serde and Serde JSON for session metadata.
- Tracing and tracing-subscriber for structured logging.
- `rpassword` for hidden password input.
- `directories` or an equivalent crate for application data directories.
- A secure random number generator for generating the SQLite store passphrase.

Use the Matrix SDK's default features, including:
- `e2e-encryption`
- `sqlite`

Do not disable these features just to simplify the initial implementation.

Commit `Cargo.lock`.

Before implementing SDK calls, consult the documentation for the installed Matrix SDK version. Do not copy examples written for older releases without checking API compatibility.

Relevant documentation:

- https://docs.rs/matrix-sdk/0.20.0/matrix_sdk/
- https://docs.rs/matrix-sdk/0.20.0/matrix_sdk/struct.Client.html
- https://docs.rs/matrix-sdk/0.20.0/matrix_sdk/struct.ClientBuilder.html
- https://github.com/matrix-org/matrix-rust-sdk/tree/main/examples/persist_session

## 4. Application type

For this phase, implement a command-line application, not a graphical or terminal chat interface.

Binary name:

`matrix-chat`

The CLI should support the following commands:

### Login

```bash
matrix-chat --profile alice login \
    --homeserver http://localhost:8008 \
    --user alice
```

Expected behavior:

1. Build a Matrix SDK client.
2. Connect to the configured homeserver.
3. Prompt for the password without echoing it to the terminal.
4. Authenticate using Matrix password authentication.
5. Set a meaningful device display name, for example `matrix-chat development`.
6. Retrieve the resulting Matrix session from the SDK.
7. Persist session metadata and the associated SDK store information.
8. Print the authenticated Matrix user ID and device ID.

Never accept passwords as command-line arguments.

### Whoami

```bash
matrix-chat --profile alice whoami
```

Expected behavior:

1. Load the stored session metadata.
2. Reconstruct the Matrix SDK client using the original homeserver URL.
3. Open the same persistent SQLite store using the original database path and passphrase.
4. Restore the Matrix session.
5. Display:
   - Matrix user ID.
   - Device ID.
   - Homeserver URL.
   - Profile name.
   - Session restoration status.

The command must work after the previous application process has exited.

### Logout

```bash
matrix-chat --profile alice logout
```

Expected behavior:

1. Restore the current session.
2. Request logout through the Matrix SDK.
3. After successful remote logout, remove the local session metadata and associated SDK store.
4. Report success.

If the remote logout fails, report the failure and do not silently discard the local session data.

### Help

```bash
matrix-chat --help
matrix-chat login --help
```

Use Clap to generate standard CLI help.

## 5. Support multiple independent profiles

The application must support multiple profiles.

For example:

```bash
matrix-chat --profile alice login \
    --homeserver http://localhost:8008 \
    --user alice

matrix-chat --profile bob login \
    --homeserver http://localhost:8008 \
    --user bob
```

Each profile must have its own:
- Matrix session.
- Device identity.
- SQLite store.
- Store encryption passphrase.
- Session metadata.

This is important because Alice and Bob will be used to test communication between two independent client instances.

Do not share an SQLite store between different profiles.

## 6. Application data layout

Use an OS-appropriate application data directory.

A suggested layout:

```text
matrix-chat/
|
+-- profiles/
    |
    +-- alice/
    |   |
    |   +-- session.json
    |   |
    |   +-- sdk-store/
    |
    +-- bob/
        |
        +-- session.json
        |
        +-- sdk-store/
```

The exact root directory should follow platform conventions (XDG on Linux, appropriate application data directories elsewhere).

### Session metadata

Persist enough information to reconstruct the Matrix SDK client.

Suggested structure:

```rust
struct PersistedClientSession {
    version: u32,
    homeserver_url: String,
    sdk_store_path: PathBuf,
    sdk_store_passphrase: String,
    matrix_session: MatrixSession,
}
```

Use the Matrix SDK's `MatrixSession` type rather than implementing a custom representation of Matrix access tokens and device identity.

The exact imports and serialization derives should be verified against the current SDK.

The metadata file and SDK store form one logical unit. They must be preserved together.

### Important security requirement

Session metadata contains sensitive information:
- Matrix access token.
- Device/session information.
- SQLite store passphrase.

For this development phase:

- Never commit session files or SDK databases.
- Add application data directories to `.gitignore` if they are inside the repository.
- Restrict Unix data directories to owner-only permissions (`0700`).
- Restrict session metadata files to owner read/write (`0600`).
- Write session metadata atomically using a temporary file followed by rename.
- Never print passwords, access tokens or store passphrases in logs.
- Do not derive `Debug` output that exposes secrets.

The file-based storage approach is acceptable for this local development milestone only. Keep the secret-storage implementation isolated so it can later be replaced with an OS credential manager/keyring.

Do not store the user's Matrix password.

## 7. Matrix SDK integration

Create a dedicated module responsible for constructing and restoring Matrix clients.

Suggested abstraction:

```rust
pub struct MatrixClientFactory;
```

Responsibilities:

- Construct a new SDK client.
- Configure the homeserver URL.
- Configure the persistent SQLite store.
- Restore an existing session.
- Return a fully initialized `matrix_sdk::Client`.

The essential client construction flow should follow this pattern:

```rust
Client::builder()
    .homeserver_url(&homeserver_url)
    .sqlite_store(&store_path, Some(&store_passphrase))
    .build()
    .await?;
```

Use the actual current SDK API and types.

### Authentication

Use the Matrix SDK authentication interface:

```rust
client.matrix_auth()
```

Authenticate with the username and password using the current password-login API.

Set an appropriate initial device display name.

After successful authentication, retrieve the Matrix session through the SDK authentication API.

Do not implement a direct HTTP login request using Reqwest. Authentication must go through the Matrix SDK.

### Session restoration

To restore a session:

1. Read the persisted session metadata.
2. Build the client with the original homeserver URL.
3. Configure the exact same SQLite store path.
4. Configure the exact same SQLite store passphrase.
5. Call the SDK's session restoration API.
6. Verify that the expected user identity is available.

The SDK store must be restored together with the Matrix session.

Do not restore the Matrix session using an in-memory store.

This is especially important because the SDK maintains encryption-related state in the persistent store.

## 8. Proposed Rust project structure

Start with a reasonably small structure:

```text
matrix-chat/
|
+-- Cargo.toml
+-- Cargo.lock
+-- README.md
+-- .gitignore
|
+-- src/
    |
    +-- main.rs
    +-- cli.rs
    +-- config.rs
    +-- error.rs
    |
    +-- commands/
    |   +-- mod.rs
    |   +-- login.rs
    |   +-- whoami.rs
    |   +-- logout.rs
    |
    +-- matrix/
        +-- mod.rs
        +-- client_factory.rs
        +-- authentication.rs
        +-- session.rs
```

Responsibilities:

| Module | Responsibility |
|---|---|
| `main.rs` | Application entry point and Tokio runtime |
| `cli.rs` | CLI definition and argument parsing |
| `config.rs` | Profiles and filesystem paths |
| `error.rs` | Application error types |
| `commands/login.rs` | Login workflow |
| `commands/whoami.rs` | Session restoration and identity display |
| `commands/logout.rs` | Logout workflow and local cleanup |
| `matrix/client_factory.rs` | SDK client construction |
| `matrix/authentication.rs` | Matrix authentication |
| `matrix/session.rs` | Session serialization and restoration |

Avoid unnecessary abstractions. This is a small client application, not a framework.

Keep Matrix SDK types out of the CLI argument parsing and filesystem configuration modules.

## 9. Error handling

Use explicit error handling.

Prefer `thiserror` for application-level error types and `anyhow` at the application boundary if useful.

Handle at least these situations:

- Homeserver unreachable.
- Invalid homeserver URL.
- Authentication failure.
- Invalid credentials.
- Profile does not exist.
- Session metadata missing.
- Session metadata malformed.
- SQLite store cannot be opened.
- Session restoration failure.
- Logout failure.
- Insufficient filesystem permissions.

Errors should explain what happened and, where appropriate, suggest a corrective action.

Do not use `unwrap()` or `expect()` for ordinary runtime operations.

Do not suppress errors during session persistence.

## 10. Logging

Use `tracing` and `tracing-subscriber`.

Support environment-based log filtering through `RUST_LOG`.

Example:

```bash
RUST_LOG=info matrix-chat --profile alice whoami
```

Log useful lifecycle information:

- Client initialization started.
- Homeserver connection successful.
- Authentication started.
- Authentication successful.
- Session persisted.
- Session restoration successful.
- Logout completed.

Never log:
- Passwords.
- Access tokens.
- Store passphrases.
- Serialized session structures.

## 11. Testing requirements

Implement unit tests for:

- Profile path generation.
- Session metadata serialization.
- Session metadata deserialization.
- Invalid or missing session files.
- Atomic metadata persistence.
- Profile isolation.

Add optional integration tests that use environment variables rather than hardcoded credentials:

```text
MATRIX_HOMESERVER
MATRIX_USERNAME
MATRIX_PASSWORD
```

Integration tests should be skippable when these values are not configured.

### Manual integration test

Use the local Synapse server.

First, authenticate Alice:

```bash
matrix-chat --profile alice login \
    --homeserver http://localhost:8008 \
    --user alice
```

Verify the identity:

```bash
matrix-chat --profile alice whoami
```

Exit the process completely.

Run `whoami` again:

```bash
matrix-chat --profile alice whoami
```

It must restore the existing session without requesting the password.

Repeat the process for Bob:

```bash
matrix-chat --profile bob login \
    --homeserver http://localhost:8008 \
    --user bob
```

Verify that Alice and Bob have independent Matrix sessions and SDK stores.

Finally, test:
- Invalid password.
- Homeserver unavailable.
- Missing profile.
- Corrupted session metadata.
- Application restart after successful login.

## 12. Out of scope

Do not implement these features in Phase 1:

- Ratatui or other graphical interfaces.
- Room listing.
- Room creation.
- Joining rooms.
- Message history.
- Sending messages.
- Receiving messages.
- Continuous synchronization.
- Typing notifications.
- Read receipts.
- Attachments.
- Push notifications.
- Federation testing.
- Custom encryption or cryptographic algorithms.
- Custom Matrix protocol implementation.
- `matrix-sdk-ui`.

The SDK should retain its standard E2EE and SQLite capabilities, but user-facing encryption verification and recovery workflows are not part of this milestone.

## 13. Future architecture

The project will evolve in the following direction:

**Phase 1 — Bootstrap and authentication**
- Project setup.
- Homeserver connection.
- Login.
- Session persistence.
- Session restoration.

**Phase 2 — Rooms and synchronization**
- List joined rooms.
- Initial synchronization.
- Continuous synchronization.
- Room membership.
- Incoming event processing.

**Phase 3 — Messaging**
- Message history.
- Send messages.
- Receive messages.
- Timeline model.
- Local echo and sending status.

**Phase 4 — User interface**
- Ratatui-based terminal interface.
- Room list.
- Message timeline.
- Message input.

**Phase 5 — Reliability**
- Reconnection.
- Error recovery.
- Graceful shutdown.
- Event deduplication.
- Failure testing.

**Phase 6 — E2EE**
- Encrypted room testing.
- Device verification.
- Encryption state recovery.
- Testing with Alice and Bob.

## 14. Definition of done

Phase 1 is complete when:

1. The project builds successfully.
2. Alice can authenticate against the local Synapse homeserver.
3. Bob can authenticate independently.
4. Each account has its own persistent SDK store.
5. Session metadata is saved securely for local development.
6. The application can be terminated and restarted.
7. The existing session can be restored without entering the password again.
8. The application displays the correct Matrix user ID and device ID.
9. Invalid credentials do not create a valid persisted session.
10. No credentials or tokens are exposed in logs.
11. `cargo fmt --check` passes.
12. `cargo clippy --all-targets -- -D warnings` passes.
13. `cargo test` passes.

## 15. Instructions for implementation

Before writing code:

1. Inspect the repository and existing files.
2. Check the installed Rust toolchain.
3. Verify current `matrix-sdk` 0.20 API signatures and examples.
4. Present a short implementation plan.

Then implement Phase 1 only.

Prefer small, understandable modules over premature abstraction.

Do not implement future phases just because the architecture anticipates them.

Do not invent Matrix SDK methods or use deprecated APIs. Consult the current SDK documentation and compile against the actual dependency versions.

After implementation:

- Run formatting.
- Run Clippy.
- Run unit tests.
- Report the files created.
- Explain how to build and run the application.
- Provide the exact commands for logging in as Alice and Bob.
- Identify any remaining limitations or security compromises.

The result should be a working, understandable Rust Matrix client foundation, not merely a collection of code snippets.
