//! Domain layer: application-level concepts as validated types.
//!
//! Matrix protocol identifiers are not redefined here: the application uses
//! Ruma's identifier types (`OwnedRoomId`, `OwnedUserId`, ...) directly. This
//! module holds only the concepts Ruma and the SDK have no type for. It does
//! not depend on the Matrix SDK client, only on Ruma's identifiers.

pub mod homeserver;
pub mod identity;
pub mod message;
pub mod profile;
pub mod room;
pub mod secrets;
pub mod synchronization;

pub use homeserver::{HomeserverUrl, HomeserverUrlError};
pub use identity::{AccessTokenStatus, LoginIdentifier, LoginIdentifierError};
pub use message::{
    ChatMessage, MessageBody, MessageBodyError, MessageEncryptionState, MessageKind, MessageLimit,
    MessagePage, MessagePaginationToken, MessageTimestamp, SendStatus, SentMessage,
};
pub use profile::{ProfileName, ProfileNameError};
pub use room::{
    EncryptionState, LeavePlan, LeaveRoomResult, PredecessorRoom, RoomCounts, RoomDisplayName,
    RoomFilter, RoomMembership, RoomSummary,
};
pub use secrets::StorePassphrase;
pub use synchronization::{SyncMode, SyncToken, SyncTokenError};
