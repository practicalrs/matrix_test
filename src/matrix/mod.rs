//! Everything that touches the Matrix SDK.

pub mod authentication;
pub mod client_factory;
pub mod messages;
pub mod rooms;
pub mod session;
pub mod synchronization;

pub use client_factory::{MatrixClientFactory, RetryPolicy};
pub use session::PersistedClientSession;
