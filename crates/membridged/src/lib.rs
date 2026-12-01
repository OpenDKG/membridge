//! membridge library surface.
//!
//! Phase 1 local-first storage slice: encrypted production store, DPAPI key
//! bootstrap and RFC 8785 content hashes.

pub mod db;
pub mod dpapi;
pub mod fts;
pub mod ids;
pub mod jcs;
pub mod keystore;
pub mod migrations;
pub mod store;
pub mod time;

/// Project version from Cargo metadata.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
