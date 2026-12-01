//! `membridged` entry point: local-first encrypted memory daemon.

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use membridge::bridge::HttpBridge;
use membridge::daemon::{self, State};
use membridge::db::Database;
use membridge::export;
use membridge::keystore::{self, Paths};
use membridge::node::NodeConfig;
use membridge::worker;
use serde_json::json;

#[derive(Debug, Parser)]
#[command(
    name = "membridged",
    version,
    about = "Local-first encrypted memory daemon"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the loopback HTTP daemon.
    Serve(ServeArgs),
    /// Create the encrypted store and apply migrations without serving.
    Init(DataArgs),
    /// Show key and database locations without revealing key material.
    KeyStatus(DataArgs),
    /// Export the database key to an explicit recovery file. Never prints the key.
    KeyExportRecovery(KeyExportArgs),
    /// Restore a lost DPAPI key from a recovery file.
    KeyRestoreRecovery(KeyRestoreArgs),
    /// Export one local memory as JSON-LD or N-Quads. Never contacts a node.
    Export(ExportArgs),
}

#[derive(Debug, Args)]
struct KeyExportArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Destination recovery file. Must not already exist.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct KeyRestoreArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Recovery file produced by key-export-recovery.
    #[arg(long)]
    from: PathBuf,

    /// Replace an existing DPAPI key file. This can make an existing database unreadable.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
struct ExportArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Memory ID to export.
    #[arg(long)]
    id: String,

    /// Output format.
    #[arg(long, value_enum, default_value_t = ExportFormat::Jsonld)]
    format: ExportFormat,

    /// Write to a file instead of stdout.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ExportFormat {
    Jsonld,
    Nquads,
}

#[derive(Debug, Args)]
struct DataArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ServeArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Loopback port. Use 0 to let the OS choose one.
    #[arg(long, default_value_t = 47192)]
    port: u16,

    /// Optional DKG V10 node base URL. Without it, share/publish queue as node_unavailable.
    #[arg(long)]
    node_url: Option<String>,

    /// Optional file containing the DKG node bearer token.
    #[arg(long)]
    node_token_file: Option<PathBuf>,

    /// Outbox worker poll interval in milliseconds.
    #[arg(long, default_value_t = 5_000)]
    worker_interval_ms: u64,

    /// Disable the background outbox worker.
    #[arg(long)]
    no_worker: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("membridged: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Serve(args) => serve(args),
        Command::Init(args) => init(&args),
        Command::KeyStatus(args) => key_status(&args),
        Command::KeyExportRecovery(args) => key_export_recovery(&args),
        Command::KeyRestoreRecovery(args) => key_restore_recovery(&args),
        Command::Export(args) => export_memory(&args),
    }
}

fn serve(args: ServeArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
    let database = Arc::new(Mutex::new(
        Database::open(&paths.db_path, &key).context("open encrypted store")?,
    ));
    database
        .lock()
        .map_err(|_| anyhow::anyhow!("encrypted store lock is poisoned"))?
        .requeue_running_jobs()
        .context("recover interrupted outbox jobs")?;
    let token = keystore::create_session_token(&paths).context("create session token")?;

    let listener = TcpListener::bind(("127.0.0.1", args.port)).context("bind loopback listener")?;
    let port = listener
        .local_addr()
        .context("read listener address")?
        .port();
    let node = NodeConfig::new(args.node_url, args.node_token_file);

    write_session_file(&paths, port)?;
    let state = Arc::new(State::new(Arc::clone(&database), token, port, node.clone()));

    if !args.no_worker {
        worker::spawn(
            Arc::clone(&database),
            Arc::new(HttpBridge::new(node)),
            Duration::from_millis(args.worker_interval_ms.max(50)),
        );
    }

    println!("membridged {}", membridge::VERSION);
    println!("data dir: {}", paths.data_dir.display());
    println!("database: {}", paths.db_path.display());
    println!("token file: {}", paths.token_path.display());
    println!(
        "worker: {}",
        if args.no_worker {
            "disabled".to_owned()
        } else {
            format!("{} ms", args.worker_interval_ms.max(50))
        }
    );
    println!("listening: http://127.0.0.1:{port}");
    std::io::stdout().flush().ok();

    daemon::serve(listener, state).context("run loopback HTTP daemon")
}

fn init(args: &DataArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
    let _database = Database::open(&paths.db_path, &key).context("open encrypted store")?;

    println!("initialized: {}", paths.db_path.display());
    println!("key file: {}", paths.key_path.display());
    Ok(())
}

fn key_status(args: &DataArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    println!("data dir: {}", paths.data_dir.display());
    println!("database: {}", paths.db_path.display());
    println!("key file: {}", paths.key_path.display());
    println!("key present: {}", paths.key_path.exists());
    println!("database present: {}", paths.db_path.exists());
    Ok(())
}

fn key_export_recovery(args: &KeyExportArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    keystore::export_recovery(&paths, &args.out).context("export recovery key")?;
    println!("recovery file: {}", args.out.display());
    println!("warning: this file contains the database key; store it offline");
    Ok(())
}

fn key_restore_recovery(args: &KeyRestoreArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    keystore::restore_recovery(&paths, &args.from, args.force)
        .context("restore DPAPI key from recovery file")?;
    println!("key file: {}", paths.key_path.display());
    Ok(())
}

fn export_memory(args: &ExportArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
    let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
    let memory = database
        .get_memory(&args.id)
        .context("read local memory")?
        .ok_or_else(|| anyhow::anyhow!("memory {} was not found", args.id))?;

    let rendered = match args.format {
        ExportFormat::Jsonld => format!(
            "{}\n",
            serde_json::to_string_pretty(&export::to_jsonld(&memory))
                .context("serialize JSON-LD export")?
        ),
        ExportFormat::Nquads => export::to_nquads(&memory).context("serialize N-Quads export")?,
    };

    match args.out.as_deref() {
        Some(path) => {
            fs::write(path, rendered)
                .with_context(|| format!("write export {}", path.display()))?;
            println!("exported: {}", path.display());
        }
        None => print!("{rendered}"),
    }
    Ok(())
}

fn write_session_file(paths: &Paths, port: u16) -> Result<()> {
    let session = json!({
        "baseUrl": format!("http://127.0.0.1:{port}"),
        "tokenFile": paths.token_path.display().to_string(),
        "pid": std::process::id(),
        "version": membridge::VERSION,
    });
    fs::write(
        &paths.session_path,
        format!("{}\n", serde_json::to_string_pretty(&session)?),
    )
    .with_context(|| format!("write {}", paths.session_path.display()))?;
    Ok(())
}
