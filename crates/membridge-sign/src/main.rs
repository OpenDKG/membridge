//! Curator signing CLI scaffold.
//!
//! Phase 2 implements detached Ed25519 signatures over the canonical snapshot
//! manifest, a pinned key-ID registry with rotation/revocation, and the
//! verifier contract shared with the daemon.

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "membridge-sign",
    version,
    about = "membridge snapshot signing CLI"
)]
struct Args {
    /// Print the planned snapshot manifest shape instead of signing.
    #[arg(long)]
    describe: bool,
}

fn main() {
    let args = Args::parse();
    eprintln!(
        "membridge-sign {} (phase 0 scaffold)",
        env!("CARGO_PKG_VERSION")
    );
    if args.describe {
        eprintln!(
            "manifest: {{ snapshot_id, key_id, version, issued_at, expires_at, sha256, records }}"
        );
    }
    eprintln!("status: signing and verification start in Phase 2");
}
