//! membridge library surface.
//!
//! Phase 0 only ships the storage and escaping spikes. The HTTP daemon, outbox
//! and snapshot verifier land after the Phase 0 exit gates are signed off.

pub mod dpapi;
pub mod fts;
pub mod store;

/// Project version from Cargo metadata.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
