//! MCP stdio adapter scaffold.
//!
//! The production adapter is Phase 4. It will expose exactly five tools:
//! `memory_remember`, `memory_find`, `memory_share`, `memory_publish` and
//! `memory_job`, proxying to the local daemon. It must never mirror the DKG
//! node's 33-tool surface.

use clap::Parser;

#[derive(Debug, Parser)]
#[command(name = "membridge-mcp", version, about = "membridge MCP stdio adapter")]
struct Args {
    /// Base URL of the local membridged HTTP API.
    #[arg(long, default_value = "http://127.0.0.1:47192")]
    base_url: String,
}

fn main() {
    let args = Args::parse();
    eprintln!(
        "membridge-mcp {} (phase 0 scaffold)",
        env!("CARGO_PKG_VERSION")
    );
    eprintln!("target daemon: {}", args.base_url);
    eprintln!(
        "tools planned: memory_remember, memory_find, memory_share, memory_publish, memory_job"
    );
    eprintln!("status: stdio server starts in Phase 4 after the daemon contract is verified");
}
