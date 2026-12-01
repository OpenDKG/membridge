//! membridge library surface.
//!
//! Phase 1 local-first slices: encrypted production store, DPAPI key bootstrap,
//! RFC 8785 content hashes, loopback HTTP daemon and durable outbox intake.
//! Live DKG publish remains an open integration gate; this crate never reports
//! a publish success without a real UAL from a node.

pub mod bridge;
pub mod daemon;
pub mod db;
pub mod dpapi;
pub mod export;
pub mod fts;
pub mod ids;
pub mod jcs;
pub mod keystore;
pub mod migrations;
pub mod node;
pub mod snapshot;
pub mod store;
pub mod time;
pub mod worker;

/// Project version from Cargo metadata.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
