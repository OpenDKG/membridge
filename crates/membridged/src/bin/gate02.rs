//! Gate 0.2 spike: Windows 11 + encrypted SQLite + WAL + FTS5 + DPAPI.
//!
//! Run with `cargo run --release --bin gate02`. The binary writes a JSON and a
//! Markdown report under `artifacts/gate02` and exits non-zero if any check
//! fails.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::Parser;
use membridge::dpapi;
use membridge::fts;
use membridge::store::{Cell, Store, Value};
use rand::RngCore;
use serde::Serialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

#[derive(Debug, Parser)]
#[command(
    name = "gate02",
    about = "Gate 0.2 encrypted SQLite + FTS5 + DPAPI spike"
)]
struct Args {
    /// Directory for keys, database files and reports.
    #[arg(long, default_value = "artifacts/gate02")]
    work_dir: PathBuf,

    /// Override the JSON report path.
    #[arg(long)]
    json_out: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct Report {
    schema_version: u32,
    run_id: String,
    started_at_unix_ms: u128,
    passed: bool,
    error: Option<String>,
    environment: Environment,
    checks: Vec<Check>,
    metrics: Metrics,
}

#[derive(Debug, Serialize)]
struct Environment {
    os: String,
    arch: String,
    family: String,
    debug_build: bool,
    package_version: String,
    executable: String,
    executable_bytes: u64,
    sqlite_version: String,
    sqlite_source_id: String,
    cipher: Option<String>,
    cipher_version: Option<String>,
}

#[derive(Debug, Serialize)]
struct Check {
    name: String,
    passed: bool,
    detail: String,
}

#[derive(Debug, Serialize, Default)]
struct Metrics {
    dpapi_roundtrip_ms: u128,
    open_ms: u128,
    schema_ms: u128,
    insert_ms: u128,
    fts_fuzz_ms: u128,
    reopen_ms: u128,
    database_bytes: u64,
    wal_bytes: u64,
    total_checks: usize,
    passed_checks: usize,
}

impl Report {
    fn new(run_id: String) -> Self {
        Self {
            schema_version: 1,
            run_id,
            started_at_unix_ms: now_ms(),
            passed: false,
            error: None,
            environment: Environment {
                os: std::env::consts::OS.to_owned(),
                arch: std::env::consts::ARCH.to_owned(),
                family: std::env::consts::FAMILY.to_owned(),
                debug_build: cfg!(debug_assertions),
                package_version: env!("CARGO_PKG_VERSION").to_owned(),
                executable: String::new(),
                executable_bytes: 0,
                sqlite_version: membridge_sqlite3mc_sys::libversion(),
                sqlite_source_id: membridge_sqlite3mc_sys::sourceid(),
                cipher: None,
                cipher_version: None,
            },
            checks: Vec::new(),
            metrics: Metrics::default(),
        }
    }

    fn check(&mut self, name: &str, passed: bool, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.to_owned(),
            passed,
            detail: detail.into(),
        });
    }
}

fn main() -> ExitCode {
    let args = Args::parse();
    let run_id = format!("{}", now_ms());
    let mut report = Report::new(run_id.clone());

    let result = run_spike(&args, &mut report);
    if let Err(error) = result {
        report.error = Some(format!("{error:#}"));
    }

    report.metrics.total_checks = report.checks.len();
    report.metrics.passed_checks = report.checks.iter().filter(|check| check.passed).count();
    report.passed = report.error.is_none() && report.checks.iter().all(|check| check.passed);

    if let Err(error) = write_reports(&args, &run_id, &report) {
        eprintln!("failed to write report: {error:#}");
        return ExitCode::FAILURE;
    }

    print_summary(&report);

    if report.passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_spike(args: &Args, report: &mut Report) -> Result<()> {
    let run_dir = args.work_dir.join(format!("run-{}", report.run_id));
    fs::create_dir_all(&run_dir)
        .with_context(|| format!("create spike directory {}", run_dir.display()))?;

    let executable = std::env::current_exe().context("resolve current executable")?;
    let executable_bytes = fs::metadata(&executable)
        .with_context(|| format!("read executable metadata {}", executable.display()))?
        .len();
    report.environment.executable = executable.display().to_string();
    report.environment.executable_bytes = executable_bytes;

    // --- DPAPI key wrapping -------------------------------------------------
    let key_path = run_dir.join("gate02.key.dpapi");
    if !key_path.exists() {
        let mut generated = Zeroizing::new(vec![0_u8; 32]);
        rand::rng().fill_bytes(generated.as_mut_slice());
        let wrapped = dpapi::protect(&generated).context("DPAPI protect generated key")?;
        fs::write(&key_path, &wrapped)
            .with_context(|| format!("write wrapped key {}", key_path.display()))?;
    }

    let wrapped = fs::read(&key_path).with_context(|| format!("read {}", key_path.display()))?;
    let protected_started = Instant::now();
    let key = dpapi::unprotect(&wrapped).context("DPAPI unprotect master key")?;
    report.metrics.dpapi_roundtrip_ms = protected_started.elapsed().as_millis();
    report.check(
        "dpapi_roundtrip",
        key.len() == 32,
        format!("unprotected {} bytes", key.len()),
    );
    if key.len() != 32 {
        bail!("DPAPI key has {} bytes, expected 32", key.len());
    }

    // --- Encrypted store, WAL, schema --------------------------------------
    let db_path = run_dir.join("gate02.db");
    for suffix in ["", "-wal", "-shm"] {
        let candidate = PathBuf::from(format!("{}{suffix}", db_path.display()));
        if candidate.exists() {
            fs::remove_file(&candidate)
                .with_context(|| format!("remove stale {}", candidate.display()))?;
        }
    }

    let open_started = Instant::now();
    let store = Store::open_encrypted(&db_path, &key).context("open encrypted database")?;
    report.metrics.open_ms = open_started.elapsed().as_millis();
    report.check(
        "encrypted_open",
        true,
        "key applied before first header read",
    );

    let journal_mode = store
        .query_text("PRAGMA journal_mode=WAL", &[])
        .context("enable WAL")?;
    report.check(
        "wal_mode",
        journal_mode.eq_ignore_ascii_case("wal"),
        format!("journal_mode={journal_mode}"),
    );

    report.environment.cipher = query_optional_text(&store, "PRAGMA cipher").ok().flatten();
    report.environment.cipher_version = query_optional_text(&store, "PRAGMA cipher_version")
        .ok()
        .flatten();
    report.check(
        "cipher_reported",
        report
            .environment
            .cipher
            .as_deref()
            .is_some_and(|value| !value.is_empty()),
        format!(
            "cipher={:?} version={:?}",
            report.environment.cipher, report.environment.cipher_version
        ),
    );

    let schema_started = Instant::now();
    store
        .exec_batch(
            r#"
            CREATE TABLE memories (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                tags TEXT NOT NULL DEFAULT '',
                content_hash TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE VIRTUAL TABLE memories_fts USING fts5(
                title,
                body,
                tags,
                content='memories',
                content_rowid='rowid',
                tokenize='unicode61 remove_diacritics 2'
            );

            CREATE TRIGGER memories_ai AFTER INSERT ON memories BEGIN
                INSERT INTO memories_fts(rowid, title, body, tags)
                VALUES (new.rowid, new.title, new.body, new.tags);
            END;

            CREATE TRIGGER memories_ad AFTER DELETE ON memories BEGIN
                INSERT INTO memories_fts(memories_fts, rowid, title, body, tags)
                VALUES ('delete', old.rowid, old.title, old.body, old.tags);
            END;

            CREATE TRIGGER memories_au AFTER UPDATE ON memories BEGIN
                INSERT INTO memories_fts(memories_fts, rowid, title, body, tags)
                VALUES ('delete', old.rowid, old.title, old.body, old.tags);
                INSERT INTO memories_fts(rowid, title, body, tags)
                VALUES (new.rowid, new.title, new.body, new.tags);
            END;
            "#,
        )
        .context("create memories + FTS5 schema")?;
    report.metrics.schema_ms = schema_started.elapsed().as_millis();
    report.check(
        "fts5_schema",
        true,
        "external-content FTS5 table and triggers created",
    );

    let insert_started = Instant::now();
    let records = [
        (
            "mb_gate02_1",
            "Unrestricted tool execution detected",
            "A shell command ran without approval. stack trace: thread 'main' panicked at src\\\\main.rs:10:5",
            "security high",
        ),
        (
            "mb_gate02_2",
            "Меморија и белешке",
            "Локална шифрована меморија за агенте.",
            "privacy local",
        ),
        (
            "mb_gate02_3",
            "Path handling notes",
            "C:\\\\Users\\\\llm\\\\repo\\\\file.rs and regex ^(foo|bar)+$",
            "paths",
        ),
    ];

    store.exec_batch("BEGIN IMMEDIATE")?;
    for (id, title, body, tags) in records {
        let hash = Sha256::digest(format!("{id}\n{title}\n{body}\n{tags}"));
        store
            .execute(
                "INSERT INTO memories(id, title, body, tags, content_hash, created_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                &[
                    Value::Text(id),
                    Value::Text(title),
                    Value::Text(body),
                    Value::Text(tags),
                    Value::Text(&format!("sha256:{hash:x}")),
                    Value::Integer(now_ms() as i64),
                ],
            )
            .with_context(|| format!("insert memory {id}"))?;
    }
    store.exec_batch("COMMIT")?;
    report.metrics.insert_ms = insert_started.elapsed().as_millis();

    let total = store.query_i64("SELECT count(*) FROM memories", &[])?;
    report.check(
        "rows_persisted",
        total == records.len() as i64,
        format!("memories={total}"),
    );

    // --- FTS query escaping ------------------------------------------------
    let fuzz_started = Instant::now();
    let known_queries = [
        ("unrestricted tool", 1_i64),
        ("security", 1),
        ("меморија", 1),
        ("does-not-exist-anywhere", 0),
    ];

    for (text, expected) in known_queries {
        let escaped = fts::escape(text);
        let actual = match escaped.as_deref() {
            Some(query) => fts_count(&store, query)
                .with_context(|| format!("known FTS query {text:?} -> {query:?}"))?,
            None => 0,
        };
        report.check(
            &format!("fts_known_{text}"),
            actual == expected,
            format!("escaped={escaped:?} matches={actual} expected={expected}"),
        );
    }

    let operator_inputs = [
        "AND",
        "OR",
        "NOT",
        "NEAR",
        "NEAR(a b, 2)",
        "*",
        "\"",
        "^",
        ":",
        "(",
        ")",
        "title:secret",
        "foo* bar^ baz: (qux)",
        "he said \"hi\"",
        "thread 'main' panicked at src\\main.rs:10:5",
        "C:\\Users\\llm\\repo\\file.rs",
        "^(foo|bar)+$",
        "a-b-c",
        "emoji 😀 test",
        "\0\u{1f}",
        &"long ".repeat(2_000),
    ];

    let mut failures = Vec::new();
    for input in operator_inputs {
        let Some(query) = fts::escape(input) else {
            continue;
        };
        if let Err(error) = fts_count(&store, &query) {
            failures.push(format!("{input:?} -> {query:?}: {error}"));
        }
    }
    report.check(
        "fts5_operator_fuzz",
        failures.is_empty(),
        format!(
            "{} fixed hostile inputs; failures={failures:?}",
            operator_inputs.len()
        ),
    );

    let mut random_failures = Vec::new();
    for input in pseudo_random_inputs(256) {
        let Some(query) = fts::escape(&input) else {
            continue;
        };
        if let Err(error) = fts_count(&store, &query) {
            random_failures.push(format!("{input:?} -> {query:?}: {error}"));
        }
    }
    report.check(
        "fts5_random_fuzz",
        random_failures.is_empty(),
        format!("256 generated inputs; failures={random_failures:?}"),
    );

    let injection = "x' OR 1=1 --";
    let escaped_injection = fts::escape(injection).unwrap_or_default();
    let injection_matches = fts_count(&store, &escaped_injection)?;
    report.check(
        "fts5_injection_neutralized",
        injection_matches == 0,
        format!("input={injection:?} escaped={escaped_injection:?} matches={injection_matches}"),
    );
    report.metrics.fts_fuzz_ms = fuzz_started.elapsed().as_millis();

    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    report.metrics.wal_bytes = fs::metadata(&wal_path).map(|meta| meta.len()).unwrap_or(0);
    report.check(
        "wal_file_present",
        report.metrics.wal_bytes > 0,
        format!(
            "{} bytes at {}",
            report.metrics.wal_bytes,
            wal_path.display()
        ),
    );

    store.close().context("close encrypted database")?;
    report.check("clean_close", true, "database closed cleanly");

    // --- Ciphertext at rest, reopen, wrong key ------------------------------
    let bytes = fs::read(&db_path).with_context(|| format!("read {}", db_path.display()))?;
    report.metrics.database_bytes = bytes.len() as u64;
    let header = &bytes[..bytes.len().min(16)];
    report.check(
        "encrypted_header",
        header != b"SQLite format 3\0",
        format!("header={}", hex::encode(header)),
    );
    let plaintext_marker = b"Unrestricted tool execution detected";
    let contains_plaintext = bytes
        .windows(plaintext_marker.len())
        .any(|window| window == plaintext_marker);
    report.check(
        "no_plaintext_marker",
        !contains_plaintext,
        "known record title absent from the database file",
    );

    let reopen_started = Instant::now();
    let reopened = Store::open_encrypted(&db_path, &key).context("reopen encrypted database")?;
    report.metrics.reopen_ms = reopen_started.elapsed().as_millis();
    let reopened_count = reopened.query_i64("SELECT count(*) FROM memories", &[])?;
    report.check(
        "reopen_same_key",
        reopened_count == records.len() as i64,
        format!("memories={reopened_count}"),
    );
    let reopened_matches = fts_count(&reopened, &fts::escape("unrestricted tool").unwrap())?;
    report.check(
        "reopen_fts",
        reopened_matches == 1,
        format!("matches={reopened_matches}"),
    );
    reopened.close().context("close reopened database")?;

    let wrong_key = Zeroizing::new(vec![0xA5_u8; 32]);
    match Store::open_encrypted(&db_path, &wrong_key) {
        Ok(store) => {
            let _ = store.close();
            report.check(
                "wrong_key_rejected",
                false,
                "wrong key unexpectedly opened the database",
            );
        }
        Err(error) => {
            report.check(
                "wrong_key_rejected",
                true,
                format!("open failed as expected: {error}"),
            );
        }
    }

    Ok(())
}

fn fts_count(store: &Store, escaped_query: &str) -> Result<i64> {
    Ok(store.query_i64(
        "SELECT count(*) FROM memories_fts WHERE memories_fts MATCH ?1",
        &[Value::Text(escaped_query)],
    )?)
}

fn query_optional_text(store: &Store, sql: &str) -> Result<Option<String>> {
    let rows = store.query_rows(sql, &[])?;
    let value = rows
        .into_iter()
        .next()
        .and_then(|row| row.into_iter().next())
        .and_then(|cell| match cell {
            Cell::Text(text) => Some(text),
            Cell::Integer(number) => Some(number.to_string()),
            _ => None,
        });
    Ok(value)
}

fn pseudo_random_inputs(count: usize) -> Vec<String> {
    const ALPHABET: &[char] = &[
        'a', 'b', 'c', 'X', 'Y', 'Z', '0', '1', '9', ' ', '_', '-', '*', '"', '\'', '^', ':', '(',
        ')', '[', ']', '{', '}', '|', '\\', '/', 'A', 'N', 'D', 'O', 'R', 'N', 'E', 'T', 'ж', 'љ',
        '😀', '\n', '\t', '\0',
    ];

    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut output = Vec::with_capacity(count);
    for _ in 0..count {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let length = (state as usize) % 64;
        let mut input = String::with_capacity(length);
        for _ in 0..length {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            input.push(ALPHABET[(state as usize) % ALPHABET.len()]);
        }
        output.push(input);
    }
    output
}

fn write_reports(args: &Args, run_id: &str, report: &Report) -> Result<()> {
    fs::create_dir_all(&args.work_dir)
        .with_context(|| format!("create {}", args.work_dir.display()))?;

    let json_path = args
        .json_out
        .clone()
        .unwrap_or_else(|| args.work_dir.join("gate02-report.json"));
    let json = serde_json::to_string_pretty(report).context("serialize report")?;
    fs::write(&json_path, format!("{json}\n"))
        .with_context(|| format!("write {}", json_path.display()))?;

    let markdown_path = args.work_dir.join("gate02-report.md");
    fs::write(&markdown_path, render_markdown(report))
        .with_context(|| format!("write {}", markdown_path.display()))?;

    let run_report = args
        .work_dir
        .join(format!("run-{run_id}"))
        .join("report.json");
    fs::write(&run_report, format!("{json}\n"))
        .with_context(|| format!("write {}", run_report.display()))?;

    Ok(())
}

fn render_markdown(report: &Report) -> String {
    let mut output = String::new();
    output.push_str("# Gate 0.2 report\n\n");
    output.push_str(&format!("- Run: `{}`\n", report.run_id));
    output.push_str(&format!("- Passed: `{}`\n", report.passed));
    output.push_str(&format!(
        "- SQLite: `{}`\n",
        report.environment.sqlite_version
    ));
    output.push_str(&format!(
        "- Cipher: `{:?}` / `{:?}`\n",
        report.environment.cipher, report.environment.cipher_version
    ));
    output.push_str(&format!(
        "- Binary: `{}` ({} bytes)\n\n",
        report.environment.executable, report.environment.executable_bytes
    ));

    output.push_str("| Check | Result | Detail |\n|---|---|---|\n");
    for check in &report.checks {
        output.push_str(&format!(
            "| {} | {} | {} |\n",
            check.name,
            if check.passed { "PASS" } else { "FAIL" },
            check.detail.replace('|', "\\|")
        ));
    }

    output.push_str("\n## Metrics\n\n");
    output.push_str(&format!(
        "- DPAPI unprotect: {} ms\n- Open: {} ms\n- Schema: {} ms\n- Insert: {} ms\n- FTS fuzz: {} ms\n- Reopen: {} ms\n- DB size: {} bytes\n- WAL size while open: {} bytes\n",
        report.metrics.dpapi_roundtrip_ms,
        report.metrics.open_ms,
        report.metrics.schema_ms,
        report.metrics.insert_ms,
        report.metrics.fts_fuzz_ms,
        report.metrics.reopen_ms,
        report.metrics.database_bytes,
        report.metrics.wal_bytes
    ));

    if let Some(error) = &report.error {
        output.push_str(&format!("\n## Error\n\n```text\n{error}\n```\n"));
    }

    output
}

fn print_summary(report: &Report) {
    println!(
        "Gate 0.2 {}: {}/{} checks passed",
        if report.passed { "PASS" } else { "FAIL" },
        report.metrics.passed_checks,
        report.metrics.total_checks
    );
    println!(
        "SQLite {} | cipher {:?} | db {} bytes | binary {} bytes",
        report.environment.sqlite_version,
        report.environment.cipher,
        report.metrics.database_bytes,
        report.environment.executable_bytes
    );
    if let Some(error) = &report.error {
        eprintln!("error: {error}");
    }
    for check in report.checks.iter().filter(|check| !check.passed) {
        eprintln!("FAILED {}: {}", check.name, check.detail);
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}
