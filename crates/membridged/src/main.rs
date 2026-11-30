//! Daemon entry point.
//!
//! Phase 0 intentionally stops at the storage/conformance spikes. This binary
//! exists so the workspace, packaging and CI shape are real from day one; the
//! hardened loopback HTTP server is Phase 1 work and must not be merged before
//! Gate 0.1 and Gate 0.2 are signed off.

fn main() {
    println!("membridged {} (phase 0 scaffold)", membridge::VERSION);
    println!("Gate 0.2 spike: cargo run --release --bin gate02");
    println!("Status: not serving HTTP until Phase 0 exit gates pass.");
}
