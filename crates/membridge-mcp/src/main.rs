//! MCP stdio adapter for the membridge five-call memory contract.
//!
//! Exactly five tools are exposed: `memory_remember`, `memory_find`,
//! `memory_share`, `memory_publish` and `memory_job`. The adapter never mirrors
//! the DKG node's tool surface. It only talks to the local daemon over loopback
//! HTTP and never opens the encrypted database.

mod client;
mod server;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use crate::client::HttpDaemonClient;
use crate::server::McpServer;

#[derive(Debug, Parser)]
#[command(name = "membridge-mcp", version, about = "membridge MCP stdio adapter")]
struct Args {
    /// Base URL of the local membridged HTTP API.
    #[arg(long, default_value = "http://127.0.0.1:47192")]
    base_url: String,

    /// File containing the per-session bearer token.
    #[arg(long)]
    token_file: Option<PathBuf>,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let client = match HttpDaemonClient::new(&args.base_url, args.token_file.as_deref()) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("membridge-mcp: {error}");
            return ExitCode::FAILURE;
        }
    };

    eprintln!(
        "membridge-mcp {} (five tools, daemon {})",
        env!("CARGO_PKG_VERSION"),
        args.base_url
    );

    let server = McpServer::new(client);
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        if let Some(response) = server.handle_line(&line) {
            match serde_json::to_string(&response) {
                Ok(encoded) => {
                    if writeln!(stdout, "{encoded}").is_err() || stdout.flush().is_err() {
                        break;
                    }
                }
                Err(error) => {
                    eprintln!("membridge-mcp: response serialization failed: {error}");
                    break;
                }
            }
        }
    }

    ExitCode::SUCCESS
}
