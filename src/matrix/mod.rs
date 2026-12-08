//! Everything that touches the Matrix SDK.

pub mod authentication;
pub mod client_factory;
pub mod session;

pub use client_factory::MatrixClientFactory;
pub use session::PersistedClientSession;
