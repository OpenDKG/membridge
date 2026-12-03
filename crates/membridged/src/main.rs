//! `membridged` entry point: local-first encrypted memory daemon.

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use membridge::bridge::HttpBridge;
use membridge::daemon::{self, State};
use membridge::db::Database;
use membridge::export;
use membridge::keystore::{self, Paths};
use membridge::node::NodeConfig;
use membridge::snapshot::{KeyRegistry, fetch_bundle, verify_bundle};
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
    /// Verify, apply or inspect signed baseline snapshots.
    Snapshot(SnapshotArgs),
    /// Check local key, store, token, snapshot and optional node readiness.
    Doctor(DoctorArgs),
    /// Copy the encrypted database after a WAL checkpoint.
    Backup(BackupArgs),
    /// Prune old audit events, terminal jobs, and inactive snapshot records, then compact.
    Prune(PruneArgs),
}

#[derive(Debug, Args)]
struct PruneArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Keep audit events and completed/failed outbox jobs newer than this many days.
    #[arg(long, default_value_t = 30)]
    retain_days: u64,

    /// Skip SQLite VACUUM after pruning (still runs WAL checkpoint).
    #[arg(long)]
    no_vacuum: bool,
}

#[derive(Debug, Args)]
struct BackupArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Destination file. Must not already exist.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, Args)]
struct DoctorArgs {
    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Optional DKG node URL to probe.
    #[arg(long)]
    node_url: Option<String>,

    /// Optional node token file for the readiness probe.
    #[arg(long)]
    node_token_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct SnapshotArgs {
    #[command(subcommand)]
    action: SnapshotAction,
}

#[derive(Debug, Subcommand)]
enum SnapshotAction {
    /// Verify a bundle against a pinned key registry without changing the store.
    Verify(SnapshotVerifyArgs),
    /// Verify and atomically apply a bundle.
    Apply(SnapshotApplyArgs),
    /// Download a signed bundle over HTTPS, verify it, and apply it if newer.
    Pull(SnapshotPullArgs),
    /// Show the active snapshot and rules freshness.
    Status(DataArgs),
}

#[derive(Debug, Args)]
struct SnapshotPullArgs {
    /// HTTPS URL of the compressed signed snapshot bundle.
    #[arg(long)]
    url: String,

    /// Pinned key registry JSON.
    #[arg(long)]
    keys: PathBuf,

    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Allow plain http:// for loopback URLs (127.0.0.1 / localhost) in local testing.
    #[arg(long)]
    allow_loopback_http: bool,
}

#[derive(Debug, Args)]
struct SnapshotVerifyArgs {
    /// Compressed snapshot bundle.
    #[arg(long)]
    bundle: PathBuf,

    /// Pinned key registry JSON.
    #[arg(long)]
    keys: PathBuf,
}

#[derive(Debug, Args)]
struct SnapshotApplyArgs {
    /// Compressed snapshot bundle.
    #[arg(long)]
    bundle: PathBuf,

    /// Pinned key registry JSON.
    #[arg(long)]
    keys: PathBuf,

    /// Data directory. Defaults to %LOCALAPPDATA%\membridge on Windows.
    #[arg(long)]
    data_dir: Option<PathBuf>,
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
        Command::Snapshot(args) => snapshot(&args),
        Command::Doctor(args) => doctor(&args),
        Command::Backup(args) => backup(&args),
        Command::Prune(args) => prune(&args),
    }
}

fn prune(args: &PruneArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
    let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
    let report = database
        .prune(args.retain_days, !args.no_vacuum)
        .context("prune local store")?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn backup(args: &BackupArgs) -> Result<()> {
    if args.out.exists() {
        bail!("backup file already exists: {}", args.out.display());
    }
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
    {
        let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
        database.checkpoint().context("checkpoint WAL")?;
    }
    fs::copy(&paths.db_path, &args.out)
        .with_context(|| format!("copy database to {}", args.out.display()))?;
    println!("backup: {}", args.out.display());
    println!("encrypted database copied after WAL checkpoint");
    Ok(())
}

fn doctor(args: &DoctorArgs) -> Result<()> {
    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut failed = false;
    let mut push = |name: &str, status: &str, detail: String| {
        if status == "fail" {
            failed = true;
        }
        checks.push(json!({"name": name, "status": status, "detail": detail}));
    };

    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    push("data_dir", "pass", paths.data_dir.display().to_string());
    let key = match keystore::load_or_create_key(&paths) {
        Ok(key) => {
            push(
                "key",
                "pass",
                format!(
                    "{} at {}",
                    keystore::backend_name(&paths),
                    key_location(&paths)
                ),
            );
            key
        }
        Err(error) => {
            push("key", "fail", error.to_string());
            let report = json!({"ok": false, "checks": checks});
            println!("{}", serde_json::to_string_pretty(&report)?);
            bail!("doctor found failing checks");
        }
    };
    let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
    let schema = database.schema_version().context("read schema version")?;
    push("store", "pass", format!("schema version {schema}"));
    push(
        "token_file",
        if paths.token_path.exists() {
            "pass"
        } else {
            "warn"
        },
        if paths.token_path.exists() {
            format!("present at {}", paths.token_path.display())
        } else {
            "not created until the daemon starts".to_owned()
        },
    );
    match database.active_snapshot().context("read active snapshot")? {
        Some(snapshot) => push(
            "snapshot",
            "pass",
            format!(
                "version {} ({:?}), rulesStatus={}",
                snapshot.version, snapshot.kind, snapshot.rules_status
            ),
        ),
        None => push(
            "snapshot",
            "warn",
            "no active snapshot; rulesStatus=stale".to_owned(),
        ),
    }
    if let Some(url) = &args.node_url {
        let config = NodeConfig::new(Some(url.clone()), args.node_token_file.clone());
        match membridge::node::check(&config) {
            membridge::node::Readiness::Ready => push(
                "node",
                "pass",
                "configured node is funded and reachable".to_owned(),
            ),
            membridge::node::Readiness::Unavailable { code, message } => {
                push("node", "warn", format!("{code}: {message}"))
            }
            membridge::node::Readiness::FundingRequired { message } => {
                push("node", "warn", format!("funding_required: {message}"))
            }
        }
    } else {
        push(
            "node",
            "warn",
            "no node URL supplied; local-only mode".to_owned(),
        );
    }

    let report = json!({
        "ok": !failed,
        "schemaVersion": schema,
        "checks": checks,
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    if failed {
        bail!("doctor found failing checks");
    }
    Ok(())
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
    let state = Arc::new(State::new(
        Arc::clone(&database),
        token,
        port,
        node.clone(),
        !args.no_worker,
    ));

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
    println!("key backend: {}", keystore::backend_name(&paths));
    println!("key location: {}", key_location(&paths));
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
    println!("key backend: {}", keystore::backend_name(&paths));
    println!("key location: {}", key_location(&paths));
    Ok(())
}

fn key_status(args: &DataArgs) -> Result<()> {
    let paths = Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
    println!("data dir: {}", paths.data_dir.display());
    println!("database: {}", paths.db_path.display());
    println!("key backend: {}", keystore::backend_name(&paths));
    println!("key location: {}", key_location(&paths));
    match keystore::key_present(&paths) {
        Ok(present) => println!("key present: {present}"),
        Err(error) => println!("key present: unknown ({error})"),
    }
    println!("database present: {}", paths.db_path.exists());
    Ok(())
}

fn key_location(paths: &Paths) -> String {
    if keystore::backend_name(paths) == "secret-service" {
        "Secret Service (D-Bus)".to_owned()
    } else {
        paths.active_key_path().display().to_string()
    }
}

fn snapshot(args: &SnapshotArgs) -> Result<()> {
    match &args.action {
        SnapshotAction::Verify(args) => {
            let verified = verify_files(&args.bundle, &args.keys)?;
            print_snapshot_summary(&verified);
            Ok(())
        }
        SnapshotAction::Apply(args) => {
            let verified = verify_files(&args.bundle, &args.keys)?;
            let paths =
                Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
            let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
            let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
            database
                .apply_snapshot(&verified)
                .context("apply signed snapshot")?;
            println!("applied snapshot: {}", verified.manifest.snapshot_id);
            println!("version: {}", verified.manifest.version);
            println!("records: {}", verified.manifest.record_count);
            Ok(())
        }
        SnapshotAction::Pull(args) => {
            let registry_bytes =
                fs::read(&args.keys).with_context(|| format!("read {}", args.keys.display()))?;
            let registry = KeyRegistry::from_json(&registry_bytes).context("parse key registry")?;
            let bundle_bytes = fetch_bundle(&args.url, args.allow_loopback_http)
                .context("download signed snapshot")?;
            let verified = verify_bundle(&bundle_bytes, &registry, &membridge::time::now_rfc3339())
                .context("verify downloaded snapshot")?;
            let paths =
                Paths::resolve(args.data_dir.as_deref()).context("resolve data directory")?;
            let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
            let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
            if let Some(active) = database.active_snapshot().context("read active snapshot")?
                && active.version == verified.manifest.version
            {
                println!("up to date: version {}", active.version);
                return Ok(());
            }
            database
                .apply_snapshot(&verified)
                .context("apply downloaded snapshot")?;
            println!("applied snapshot: {}", verified.manifest.snapshot_id);
            println!("version: {}", verified.manifest.version);
            println!("records: {}", verified.manifest.record_count);
            Ok(())
        }
        SnapshotAction::Status(data) => {
            let paths =
                Paths::resolve(data.data_dir.as_deref()).context("resolve data directory")?;
            let key = keystore::load_or_create_key(&paths).context("open DPAPI database key")?;
            let database = Database::open(&paths.db_path, &key).context("open encrypted store")?;
            match database.active_snapshot().context("read active snapshot")? {
                Some(status) => {
                    println!("{}", serde_json::to_string_pretty(&status)?);
                }
                None => println!("no active snapshot; rulesStatus=stale"),
            }
            Ok(())
        }
    }
}

fn verify_files(bundle: &PathBuf, keys: &PathBuf) -> Result<membridge::snapshot::VerifiedSnapshot> {
    let registry_bytes = fs::read(keys).with_context(|| format!("read {}", keys.display()))?;
    let registry = KeyRegistry::from_json(&registry_bytes).context("parse key registry")?;
    let bundle_bytes = fs::read(bundle).with_context(|| format!("read {}", bundle.display()))?;
    let verified = verify_bundle(&bundle_bytes, &registry, &membridge::time::now_rfc3339())
        .context("verify snapshot")?;
    Ok(verified)
}

fn print_snapshot_summary(snapshot: &membridge::snapshot::VerifiedSnapshot) {
    println!("snapshot: {}", snapshot.manifest.snapshot_id);
    println!("version: {}", snapshot.manifest.version);
    println!("kind: {}", snapshot.manifest.kind.as_str());
    if let Some(base) = snapshot.manifest.base_version {
        println!("baseVersion: {base}");
    }
    println!("key: {}", snapshot.manifest.key_id);
    println!("records: {}", snapshot.manifest.record_count);
    println!("issued: {}", snapshot.manifest.issued_at);
    println!("expires: {}", snapshot.manifest.expires_at);
    println!("bundle: {}", snapshot.bundle_sha256);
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
    println!("key backend: {}", keystore::backend_name(&paths));
    println!("key location: {}", key_location(&paths));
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
