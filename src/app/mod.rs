//! Application layer: orchestration, models and events. The CLI uses this
//! layer and never touches Matrix SDK types directly.

pub mod application;
pub mod authentication;
pub mod events;
pub mod models;

pub use application::{Access, Application, JoinOutcome, Predecessors, SyncStart};
