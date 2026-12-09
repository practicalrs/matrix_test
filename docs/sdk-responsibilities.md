# Responsibilities: application, SDK, protocol

Who does what for each operation in `matrix-chat`. "SDK" means
`matrix-sdk` 0.20 as pinned in `Cargo.lock`. "Protocol" means the Matrix
Client-Server API. "Synapse" is the local development homeserver
(`docker-compose.yml`). The application implements **no** Matrix protocol
behavior of its own: every request goes through an SDK API.

| Operation | Application responsibility | SDK responsibility | Protocol responsibility |
|---|---|---|---|
| Client construction | Choose the store path and generate the store passphrase; set the request timeout (30 s) and retry limit (2, or 10 for long-running commands). | Open and encrypt the SQLite state and crypto stores; HTTP client; retries with exponential backoff, honoring `retry_after`. | — |
| Login | Validate the homeserver URL and login identifier, check the homeserver is reachable before asking for the password, hold the profile lock, persist the session atomically, clean up on failure. | `POST /login` (`m.login.password`, `m.id.user`), create the device, start encryption setup (device keys upload). | Login API: the server picks the device ID and access token; `M_FORBIDDEN` for bad credentials. |
| Session restoration | Load and validate `session.json`, check that the restored user matches, wait (at most 10 s) for encryption setup. | `restore_session`: attach the tokens, load stored rooms and crypto state; no request needed. | — (the token is not checked by restoring). |
| Whoami | Report the result as `AccessTokenStatus`. | `GET /account/whoami`. | Returns the token's owner; `M_UNKNOWN_TOKEN` if revoked. |
| Logout | Delete local data only after the server accepted the logout. | `POST /logout`. | Invalidates the access token and deletes the device. |
| Sync | Choose the start (saved checkpoint, or none), validate the checkpoint, save `next_batch` only after a response is fully processed (and its messages printed), detect room-list changes, map errors. | `GET /sync`; store rooms, state and membership; process to-device events and decrypt; run event handlers before the response callback; retry transient failures. | `since`/`next_batch` stream positions; `limited` timelines; a token is a position, not a delivery acknowledgement. |
| Room discovery | Convert SDK rooms into `RoomSummary`; sort; keep "unknown encryption" distinct from "not encrypted". | Room list and state from the store; display name computation; `latest_encryption_state` (one state request). | Room state events (`m.room.name`, `m.room.encryption`, ...). |
| Room membership (join) | Accept an ID or alias and `--via`, sync afterwards, report a failed sync separately. | `POST /join/{roomIdOrAlias}`; mark the room joined locally. | Join rules, invitations, bans; alias resolution; federation through `via`. |
| Room membership (leave/reject) | Refuse left, banned, knocked or unknown rooms before any request; mirror the SDK's predecessor walk to warn about and refuse leaving other rooms; refuse cycles; sync afterwards and report the leave, sync and local state separately. | `Room::leave`: `POST /rooms/{id}/leave` for the room **and every known joined, invited or knocked predecessor**; forget rejected invitations; treat `M_FORBIDDEN` as already left. | Membership transitions; `m.room.create` `predecessor` and `m.room.tombstone` semantics (the predecessor claim is unverified). |
| Message history | Require a joined room; validate the limit (1 to 100) and the pagination token's transport form; reverse the backward page without sorting; convert events; never show ciphertext. | `GET /rooms/{id}/messages` (backward, filtered); decrypt where keys exist; report decryption failures. | Topological order of the returned chunk; `start`/`end` tokens; history visibility rules. |
| Send message | Validate the body (not empty or blank, at most 32 KiB encoded, unchanged); require a joined room; generate and log the transaction ID; disable retries; classify failures as rejected, not sent or uncertain. | Build the event; in encrypted rooms, query and claim keys, share the room key and encrypt; `PUT /send/{type}/{txnId}`. | Transaction ID idempotency (the same ID would be deduplicated); the server assigns the event ID; acceptance means stored by this homeserver, nothing more. |
| Receive message | Register room event handlers before syncing; convert to `ChatMessage` (text, notice, emote, unsupported, undecryptable); bounded queue with backpressure; checkpoint after delivery (at least once); report timeline gaps. | Dispatch events per room by type after decryption; pass `EncryptionInfo`; dispatch undecryptable events as `m.room.encrypted`. | Event format; per-room timeline order as served by the homeserver; `origin_server_ts` is a sender claim, not an order. |
| E2EE | Nothing beyond reporting what the SDK says (`Decrypted`, `Undecryptable`). | Olm/Megolm sessions, device tracking, key sharing, decryption, backups. | Encryption algorithms, to-device messaging, key requests. |

## Notes on Synapse behavior observed in tests

- An unusable `since` token gets `400 M_UNKNOWN` ("Invalid stream token").
  The application maps a 400 on a sync that sent a token to
  `SyncCheckpointRejected`.
- A malformed `from` token gets `400 M_INVALID_PARAM` or `M_UNKNOWN`,
  which maps to `InvalidPaginationToken`.
- The user's own leave event arrives in the next incremental sync. A
  rejected invitation is therefore forgotten by the SDK and then recorded
  again as `left`.
- Login is rate-limited (by default a burst of 5, then about one every
  5 minutes per address and account). The SDK waits out a 429 within its
  retry limit.

## What the application deliberately does not duplicate

- No independent request retries: the SDK retries, and sending is never
  retried.
- No local message cache, and no copy of room state.
- No second store of the access token: it lives only in the
  `MatrixSession` the SDK restores.
- No custom event ordering or deduplication: the server's and SDK's
  order is shown as is, and duplicates are possible after a restart.
- The predecessor walk in `leave_plan` **is** a deliberate duplicate. It
  only predicts what `Room::leave` will do, so the user can be warned. It
  never sends requests itself.
