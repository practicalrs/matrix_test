# Matrix Rust Client — Phase 2.6
## Domain Types and Type Safety

## 1. Objective

Refactor the existing application to use strongly typed domain models instead of primitive types wherever those primitives represent meaningful application or protocol concepts.

The primary objectives are:

1. Eliminate primitive obsession from the application and domain layers.
2. Use Matrix/Ruma identifier types instead of strings.
3. Introduce application-specific newtypes where appropriate.
4. Replace string-based state representations with enums.
5. Make invalid states harder to represent.
6. Make conversions between external input and internal domain types explicit.
7. Preserve existing behavior and persisted data compatibility.

This phase is a refactoring milestone. It must not introduce new user-facing functionality.

The application remains a headless CLI client.

## 2. Existing environment

Continue using the existing project and dependencies.

The project already implements:

- Authentication.
- Multiple profiles.
- Session persistence and restoration.
- Homeserver configuration.
- One-shot synchronization.
- Continuous synchronization.
- Synchronization checkpoint persistence.
- Room discovery.
- Room details.
- Room joining.
- Leaving rooms.
- Invitation rejection.

All existing commands and behavior must remain operational.

Before implementing, inspect the actual dependency versions resolved in `Cargo.lock`. Use the corresponding Matrix SDK and Ruma APIs rather than assuming that documentation for another release is compatible.

## 3. General type-design principles

Adopt the following rules throughout the project.

### 3.1 Prefer existing domain types

Before defining a newtype, check whether an appropriate type already exists in:

- Matrix SDK.
- Ruma.
- `url`.
- `chrono`, `time` or another already-used time library.
- Existing application modules.

Do not create duplicate representations of concepts that are already strongly typed.

### 3.2 Use newtypes for application-specific concepts

When two values have different meanings but share the same underlying representation, represent them using different types.

For example:

```rust
pub struct ProfileName(String);

pub struct SyncToken(String);
```

These types should not be interchangeable.

### 3.3 Use enums for finite state

Do not represent finite application states using strings or unrelated booleans.

Prefer:

```rust
pub enum RoomMembership {
    Joined,
    Invited,
    Left,
    Banned,
    Unknown,
}
```

Instead of:

```rust
pub membership: String
```

### 3.4 Keep type internals private

Application-specific newtypes should have private fields.

Construction must happen through explicit constructors or appropriate conversion traits.

For validated values, prefer `TryFrom` or `FromStr` over an unrestricted `From<String>` implementation.

### 3.5 Do not introduce types without a reason

The objective is semantic type safety, not wrapping every primitive.

Plain strings remain appropriate for arbitrary user-provided text, log messages and display output.

Do not create abstractions that have no meaningful validation, semantics or type-safety benefit.

### 3.6 Avoid type aliases as a substitute for newtypes

This is not acceptable:

```rust
pub type RoomId = String;
```

A type alias does not create a distinct type and therefore does not prevent accidental interchange.

Use Ruma's identifier types instead.

---

# 4. Matrix protocol identifiers

Use Ruma's existing identifier types throughout the application.

Prefer owned variants when identifiers are stored in structs, retained across asynchronous operations or returned from application services.

Use borrowed variants where ownership is not needed.

The following mapping is recommended:

| Concept | Preferred type |
|---|---|
| Room identifier | `OwnedRoomId` / `&RoomId` |
| User identifier | `OwnedUserId` / `&UserId` |
| Event identifier | `OwnedEventId` / `&EventId` |
| Room alias | `OwnedRoomAliasId` / `&RoomAliasId` |
| Device identifier | `OwnedDeviceId` / `&DeviceId` |
| Server name | `OwnedServerName` / `&ServerName` |
| Transaction identifier | Corresponding Ruma transaction ID type |

Use the appropriate types exposed by the Ruma version resolved through the Matrix SDK.

Do not introduce custom wrappers around these types unless there is a specific application-level reason.

### 4.1 Room IDs

This is a particularly important requirement.

Replace:

```rust
pub struct RoomSummary {
    pub room_id: String,
}
```

With:

```rust
pub struct RoomSummary {
    pub room_id: OwnedRoomId,
}
```

Service interfaces should accept typed identifiers:

```rust
pub async fn show_room(
    &self,
    room_id: &RoomId,
) -> Result<RoomSummary>;
```

Do not accept arbitrary strings inside the application or Matrix adapter layers when a typed identifier is expected.

Parse user input at the CLI boundary.

Both legacy and room-version-12 room identifiers must work.

Examples:

Legacy:

```text
!opaque_id:matrix.localhost
```

Room version 12:

```text
!opaque_id
```

Room identifiers must be treated as opaque values.

Never:

- Append a server name to a room ID.
- Extract a server name from a room ID.
- Normalize a room ID manually.
- Assume all room IDs contain a domain component.

### 4.2 User IDs and device IDs

Use typed identifiers for authenticated identity and device information.

For example:

```rust
pub struct AuthenticatedIdentity {
    pub user_id: OwnedUserId,
    pub device_id: OwnedDeviceId,
}
```

Use the Matrix SDK's session types when possible rather than duplicating session identity fields.

### 4.3 Room aliases

Distinguish room aliases from room IDs.

Do not represent both using the same application-level string.

Joining by alias and retrieving a room by ID are different operations.

Use the corresponding Ruma types at their respective boundaries.

---

# 5. Application-specific newtypes

Introduce the following application-level types where applicable.

## 5.1 ProfileName

Represents the local application profile identifier.

```rust
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ProfileName(String);
```

Requirements:

- Private inner field.
- Validated construction.
- `Display` implementation.
- `AsRef<str>` where useful.
- `Clone`, `Eq` and `Hash` where appropriate.
- Serde serialization compatible with the existing string representation.

Suggested validation:

- Non-empty.
- Maximum length of 64 characters.
- ASCII alphanumeric characters, hyphen and underscore only.
- No path separators.
- No `.` or `..` path components.
- No whitespace.

The validation exists primarily to prevent profile names from escaping the application's profile directory.

Example:

```rust
let profile = ProfileName::try_from("alice")?;
```

Invalid example:

```rust
ProfileName::try_from("../other-directory")?;
```

Must return a validation error.

All profile-related operations should use `ProfileName` rather than arbitrary strings after CLI parsing.

## 5.2 HomeserverUrl

Represents the configured Matrix homeserver URL.

Use a newtype over `url::Url`:

```rust
pub struct HomeserverUrl(Url);
```

Requirements:

- Private inner field.
- Validated construction.
- `Display` implementation.
- Access to the underlying URL through an explicit method.
- Serde representation compatible with the existing string configuration.

Validation:

- Only HTTP and HTTPS schemes.
- A valid host must be present.
- Reject embedded username/password credentials.
- Reject fragments and query parameters.
- Preserve valid path components rather than assuming that every homeserver is hosted at `/`.

HTTP must remain permitted for the existing local development environment.

Do not confuse `HomeserverUrl` with `OwnedServerName`.

These concepts represent different things.

## 5.3 SyncToken

Represents the synchronization position returned by the Matrix synchronization API.

```rust
#[derive(Clone, PartialEq, Eq)]
pub struct SyncToken(String);
```

Requirements:

- Private inner field.
- Treat the token as opaque.
- Do not inspect or modify its contents.
- Do not construct tokens from arbitrary application values.
- Preserve its existing serialized string representation.
- Avoid exposing token values in logs.

If the SDK/Ruma version provides a suitable public synchronization-token type that can be used and persisted directly, evaluate that option first.

Otherwise, use this application-specific newtype.

The application should never perform string operations on a synchronization token except at serialization boundaries.

## 5.4 StorePassphrase

Represent the local SDK database passphrase using a dedicated secret type.

The current implementation persists the passphrase as part of local session metadata. Preserve that behavior in this refactoring unless the existing implementation has already moved to another storage mechanism.

Requirements:

- Do not derive `Debug`.
- Do not expose the inner string through ordinary logging or formatting.
- Provide an explicit method for accessing the secret when opening the SDK store.
- Do not implement unrestricted conversions to `String`.
- Avoid accidental cloning where possible.
- Keep serialization behavior explicit and isolated in the persistence layer.

Consider using an existing secret-handling crate if already present. Do not introduce an unnecessary dependency solely for a simple wrapper.

This phase is not intended to redesign the secret-storage mechanism.

However, type safety must not make secret exposure easier.

---

# 6. Application domain models

Refactor application models to use meaningful types.

## 6.1 RoomSummary

Suggested structure:

```rust
pub struct RoomSummary {
    pub room_id: OwnedRoomId,
    pub display_name: RoomDisplayName,
    pub membership: RoomMembership,
    pub encryption: EncryptionState,
}
```

The exact fields should reflect the existing implementation.

### RoomDisplayName

Consider introducing a dedicated type for the computed room display name:

```rust
pub struct RoomDisplayName(String);
```

It must remain distinct from `OwnedRoomId`.

An empty display name should be handled deliberately, with an appropriate fallback to the room ID.

### RoomMembership

Use:

```rust
pub enum RoomMembership {
    Joined,
    Invited,
    Left,
    Banned,
    Unknown,
}
```

Map Matrix SDK membership information into this application-level enum.

Do not use string comparisons to determine membership state.

### EncryptionState

Use:

```rust
pub enum EncryptionState {
    Encrypted,
    NotEncrypted,
    Unknown,
}
```

Unknown must remain distinct from not encrypted.

Do not treat unavailable encryption metadata as proof that a room is unencrypted.

## 6.2 LeaveRoomResult

Represent the outcome of a room-leave operation with an enum.

For example:

```rust
pub enum LeaveRoomResult {
    Left,
    InvitationRejected,
    AlreadyLeft,
}
```

Adapt this to the existing implementation.

Do not encode operation results as arbitrary strings or boolean combinations.

The result must distinguish successful room departure from synchronization failure after departure.

## 6.3 ConnectionState

Use an enum for the application connection state.

For example:

```rust
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Synchronizing,
    Failed,
}
```

Adapt variants to the actual current application behavior.

Avoid representing this using multiple independent booleans such as:

```rust
is_connected: bool,
is_syncing: bool,
has_failed: bool,
```

These combinations can represent contradictory states.

---

# 7. Other semantic types

Audit existing code for additional values that deserve stronger typing.

Examples:

| Concept | Recommendation |
|---|---|
| Authentication identity | SDK session / typed user and device IDs |
| Login identifier | Dedicated type if localpart and full user ID are both supported |
| Sync position | `SyncToken` or suitable SDK type |
| Profile directory name | `ProfileName` |
| Homeserver URL | `HomeserverUrl` |
| Room ID | Ruma type |
| Room alias | Ruma type |
| Event ID | Ruma type |
| Database passphrase | `StorePassphrase` |
| Room membership | Enum |
| Encryption state | Enum |
| Room display name | `RoomDisplayName`, if useful |
| Timestamp | Existing established time type |
| Message content | Consider `MessageBody` when implementing Phase 3 |

Do not add future messaging types merely in anticipation of Phase 3.

Define them when implementing the corresponding functionality.

---

# 8. Domain module organization

Introduce a dedicated domain module.

Suggested structure:

```text
src/
|
+-- domain/
|   |
|   +-- mod.rs
|   +-- profile.rs
|   +-- homeserver.rs
|   +-- synchronization.rs
|   +-- room.rs
|   +-- identity.rs
|   +-- secrets.rs
|
+-- matrix/
|   |
|   +-- mod.rs
|   +-- client_factory.rs
|   +-- authentication.rs
|   +-- session.rs
|   +-- synchronization.rs
|   +-- rooms.rs
|
+-- app/
|   |
|   +-- mod.rs
|   +-- application.rs
|   +-- events.rs
|   +-- models.rs
|
+-- commands/
```

The exact structure may be adjusted to the existing project.

### Domain layer

Owns application-level concepts, validated newtypes and domain models.

### Matrix adapter

Responsible for translating between application types and Matrix SDK types.

Do not allow arbitrary SDK implementation details to spread throughout the CLI.

### CLI layer

Responsible for parsing external input and converting it into validated application types.

---

# 9. Boundary conversions

Conversions should happen at explicit boundaries.

The expected flow for a room lookup is:

```text
CLI input
   |
   | String
   v
Parse and validate
   |
   | OwnedRoomId
   v
Application service
   |
   | &RoomId
   v
Matrix adapter
   |
   v
Matrix SDK
```

The reverse direction:

```text
Matrix SDK
   |
   | OwnedRoomId
   v
Application domain model
   |
   v
CLI presentation
   |
   | String / Display
   v
Terminal output
```

Requirements:

- Parse identifiers once at the external boundary.
- Avoid repeated conversion between strings and typed identifiers.
- Do not store identifiers as strings internally.
- Convert to strings only where required by an external interface.
- Prefer `Display` implementations for presentation.
- Preserve typed values in application events and service interfaces.

Do not introduce unnecessary conversions simply to move between modules.

---

# 10. Serialization and backward compatibility

This is a critical requirement.

The application already has persisted profile and session metadata.

Refactoring types must not break existing user data.

### 10.1 Transparent newtype serialization

Where an application newtype replaces an existing string field, preserve the original serialized representation.

For example:

```rust
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct SyncToken(String);
```

The serialized value must remain a JSON string, not an object containing a nested field.

Apply this approach only where its security and validation requirements are appropriate.

### 10.2 Matrix identifiers

Use Ruma's Serde implementations for Matrix identifiers.

Do not manually serialize and deserialize protocol identifiers as arbitrary strings if the typed identifier already supports Serde.

### 10.3 Existing session files

Existing session metadata must remain readable.

Verify compatibility for:

- Existing profile names.
- Homeserver URLs.
- Matrix session information.
- Synchronization tokens.
- Store paths.
- Store passphrases.

Do not silently discard existing session information.

Do not delete or recreate SDK SQLite stores during this refactoring.

If a data migration is genuinely required, implement an explicit, versioned migration.

Prefer avoiding on-disk format changes entirely.

### 10.4 Regression fixtures

Add tests using representative JSON fixtures from the existing Phase 1 and Phase 2 formats.

The new implementation must deserialize them correctly.

---

# 11. Error handling and validation

Every validated application-specific type must expose a meaningful validation error.

Examples:

```rust
pub enum ProfileNameError {
    Empty,
    TooLong,
    InvalidCharacters,
}
```

Use appropriate error types for other newtypes.

Requirements:

- Do not panic on invalid input.
- Do not silently substitute default values for invalid identifiers.
- Preserve useful parser error information.
- Provide enough context to identify which input failed.
- Do not leak credentials or secret values in error messages.

Prefer `thiserror` for application-level error definitions if consistent with the existing implementation.

---

# 12. Testing requirements

Add comprehensive unit tests for the new types.

## 12.1 ProfileName

Test:

- Valid profile names.
- Empty input.
- Invalid characters.
- Path traversal attempts.
- Excessive length.
- Serialization and deserialization.

## 12.2 HomeserverUrl

Test:

- Valid local HTTP URL.
- Valid HTTPS URL.
- Missing host.
- Unsupported scheme.
- Embedded credentials.
- Query parameters.
- Fragment.
- Valid URL with a path prefix.
- Serialization round trip.

## 12.3 SyncToken

Test:

- Serialization.
- Deserialization.
- Equality.
- Preservation of token contents.
- No unintended normalization.

Do not assume the token has a particular internal format.

## 12.4 Room identifiers

Test:

- Legacy room ID.
- Room version 12 room ID.
- Invalid room ID.
- Serialization round trip.
- Equality.
- Use in room lookup.
- Use in room leave operations.

Test other Ruma identifiers where they are used.

## 12.5 Domain enums

Test serialization and deserialization of:

- RoomMembership.
- EncryptionState.
- ConnectionState.
- LeaveRoomResult.

Ensure that unknown values from persisted application data are handled deliberately if forward compatibility is required.

## 12.6 Secret types

Test that:

- Debug formatting does not expose the secret.
- Error formatting does not expose the secret.
- Explicit access works for SDK initialization.
- Persistence behavior remains compatible with existing files.

Avoid tests that print actual production secrets.

---

# 13. Static quality requirements

After refactoring:

Run:

```bash
cargo fmt --check

cargo clippy --all-targets -- -D warnings

cargo test
```

Also inspect the source for remaining primitive usage in domain models and service interfaces.

Search for likely candidates:

```bash
grep -R "String" src/
grep -R "bool" src/
```

These searches are only audit aids.

Do not blindly replace every occurrence.

Review each remaining primitive and document why it is appropriate.

---

# 14. Definition of done

Phase 2.6 is complete when:

1. All Phase 1 functionality remains operational.
2. All Phase 2 functionality remains operational.
3. All Phase 2.5 functionality remains operational.
4. Room IDs use Ruma's typed identifier types throughout internal application code.
5. User IDs and device IDs use typed identifiers wherever relevant.
6. Room aliases are distinct from room IDs.
7. Profile names are validated newtypes.
8. Homeserver URLs are validated typed values.
9. Synchronization tokens are represented by an appropriate typed value.
10. Secret values have dedicated handling.
11. Room membership uses an enum.
12. Encryption state uses an enum.
13. Connection state uses an enum.
14. Important application models no longer use strings for semantic identifiers.
15. Service interfaces accept typed values.
16. CLI input is validated at application boundaries.
17. Existing persisted session files remain readable.
18. Existing SQLite stores remain usable.
19. No accidental secret exposure is introduced.
20. Unit and integration tests pass.
21. Formatting and Clippy pass.

---

# 15. Implementation instructions for Claude

Before modifying the code:

1. Inspect the complete existing project.
2. Inspect all implemented Phase 1, Phase 2 and Phase 2.5 functionality.
3. Inspect `Cargo.toml` and `Cargo.lock`.
4. Identify the actual Matrix SDK and Ruma versions.
5. Audit domain models, service interfaces, persistence models and CLI commands.
6. Produce a table of current primitive types and proposed replacements.
7. Identify which concepts should use existing SDK/Ruma types and which require application-specific newtypes.
8. Identify potential persistence compatibility issues.
9. Present a short, incremental refactoring plan.

Only then implement the refactoring.

### Refactoring constraints

- Do not rewrite the application from scratch.
- Do not change Matrix protocol behavior.
- Do not change CLI command semantics.
- Do not introduce new chat functionality.
- Do not modify the homeserver configuration.
- Do not recreate SQLite stores.
- Do not unnecessarily introduce new dependencies.
- Do not create a custom identifier type when Ruma already provides one.
- Do not wrap every string or primitive indiscriminately.
- Do not sacrifice backward compatibility for cleaner type definitions.

Prefer small, compiler-driven changes.

After implementation:

1. Run formatting.
2. Run Clippy.
3. Run all unit tests.
4. Run existing integration tests against Synapse where possible.
5. Test existing Alice and Bob profiles.
6. Test session restoration.
7. Test room listing.
8. Test room lookup.
9. Test room joining.
10. Test room leaving and invitation rejection.

### Final report

Provide:

- Summary of the type-system changes.
- Newtypes introduced.
- Existing SDK/Ruma types adopted.
- Remaining primitive fields and why they remain primitives.
- Changes to module organization.
- Persistence compatibility results.
- Tests performed.
- Any known limitations.

The result should be an idiomatic Rust application in which the type system communicates domain semantics and prevents accidental misuse of values.
