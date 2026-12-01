//! Versioned schema migrations.
//!
//! Migrations are applied in a single `BEGIN IMMEDIATE` transaction and their
//! SQL checksum is recorded. Opening an existing database with a changed
//! migration checksum fails closed instead of silently drifting.

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::store::{Cell, Store, StoreError, Value};
use crate::time::now_rfc3339;

/// One schema migration.
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

/// Errors from the migration runner.
#[derive(Debug, Error)]
pub enum MigrationError {
    #[error(transparent)]
    Store(#[from] StoreError),

    #[error("database schema version {found} is newer than this daemon supports ({supported})")]
    NewerSchema { found: i64, supported: i64 },

    #[error("migration {version} ({name}) checksum changed after it was applied")]
    ChecksumMismatch { version: i64, name: String },

    #[error("migration cannot use checksum prefix {0:?}")]
    BadChecksum(&'static str),
}

/// Ordered migration list. Append only; never edit an applied migration.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "core_store",
        sql: r#"
        CREATE TABLE memories (
            id TEXT PRIMARY KEY,
            namespace TEXT NOT NULL,
            type TEXT NOT NULL,
            title TEXT NOT NULL,
            tags_json TEXT NOT NULL,
            data_json TEXT NOT NULL,
            search_text TEXT NOT NULL,
            content_hash TEXT NOT NULL,
            visibility TEXT NOT NULL CHECK (visibility IN ('local', 'shared', 'published')),
            context_graph_id TEXT,
            ual TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            deleted_at TEXT
        );

        CREATE INDEX memories_namespace_type_idx ON memories(namespace, type);
        CREATE INDEX memories_created_at_idx ON memories(created_at);

        CREATE TABLE memory_tags (
            memory_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
            tag TEXT NOT NULL,
            PRIMARY KEY (memory_id, tag)
        );

        CREATE INDEX memory_tags_tag_idx ON memory_tags(tag);

        CREATE VIRTUAL TABLE memories_fts USING fts5(
            title,
            search_text,
            content='memories',
            content_rowid='rowid',
            tokenize='unicode61 remove_diacritics 2'
        );

        CREATE TRIGGER memories_ai AFTER INSERT ON memories BEGIN
            INSERT INTO memories_fts(rowid, title, search_text)
            VALUES (new.rowid, new.title, new.search_text);
        END;

        CREATE TRIGGER memories_ad AFTER DELETE ON memories BEGIN
            INSERT INTO memories_fts(memories_fts, rowid, title, search_text)
            VALUES ('delete', old.rowid, old.title, old.search_text);
        END;

        CREATE TRIGGER memories_au AFTER UPDATE ON memories BEGIN
            INSERT INTO memories_fts(memories_fts, rowid, title, search_text)
            VALUES ('delete', old.rowid, old.title, old.search_text);
            INSERT INTO memories_fts(rowid, title, search_text)
            VALUES (new.rowid, new.title, new.search_text);
        END;

        CREATE TABLE outbox_jobs (
            job_id TEXT PRIMARY KEY,
            memory_id TEXT NOT NULL REFERENCES memories(id),
            operation TEXT NOT NULL CHECK (operation IN ('share', 'publish')),
            context_graph_id TEXT NOT NULL,
            expected_access_policy TEXT CHECK (expected_access_policy IN ('private', 'public')),
            publish_epochs INTEGER,
            idempotency_key TEXT NOT NULL UNIQUE,
            payload_jsonld TEXT NOT NULL,
            remote_stage TEXT NOT NULL DEFAULT 'queued',
            remote_asset_id TEXT,
            remote_job_id TEXT,
            status TEXT NOT NULL CHECK (
                status IN ('queued', 'running', 'polling', 'blocked', 'succeeded', 'failed')
            ),
            ual TEXT,
            error_code TEXT,
            error_message TEXT,
            retryable INTEGER NOT NULL DEFAULT 1,
            attempts INTEGER NOT NULL DEFAULT 0,
            next_retry_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE INDEX outbox_jobs_status_idx ON outbox_jobs(status, next_retry_at);
        CREATE INDEX outbox_jobs_memory_idx ON outbox_jobs(memory_id, operation);

        CREATE TABLE audit_events (
            event_id TEXT PRIMARY KEY,
            timestamp TEXT NOT NULL,
            actor TEXT NOT NULL,
            action TEXT NOT NULL,
            target_id TEXT,
            metadata_json TEXT NOT NULL DEFAULT '{}'
        );

        CREATE INDEX audit_events_timestamp_idx ON audit_events(timestamp);
        CREATE INDEX audit_events_action_idx ON audit_events(action);
    "#,
    },
    Migration {
        version: 2,
        name: "snapshot_store",
        sql: r#"
            CREATE TABLE snapshot_manifests (
                snapshot_id TEXT PRIMARY KEY,
                key_id TEXT NOT NULL,
                version INTEGER NOT NULL UNIQUE,
                issued_at TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                record_count INTEGER NOT NULL,
                signature TEXT NOT NULL,
                bundle_sha256 TEXT NOT NULL,
                verified_at TEXT NOT NULL,
                active INTEGER NOT NULL DEFAULT 0 CHECK (active IN (0, 1))
            );

            CREATE UNIQUE INDEX snapshot_active_idx
                ON snapshot_manifests(active) WHERE active = 1;

            CREATE TABLE snapshot_records (
                snapshot_id TEXT NOT NULL REFERENCES snapshot_manifests(snapshot_id) ON DELETE CASCADE,
                record_id TEXT NOT NULL,
                type TEXT NOT NULL,
                key TEXT NOT NULL,
                data_json TEXT NOT NULL,
                PRIMARY KEY (snapshot_id, record_id)
            );

            CREATE INDEX snapshot_records_type_idx ON snapshot_records(type);
            CREATE INDEX snapshot_records_key_idx ON snapshot_records(key);
        "#,
    },
    Migration {
        version: 3,
        name: "snapshot_deltas",
        sql: r#"
            ALTER TABLE snapshot_manifests ADD COLUMN kind TEXT NOT NULL DEFAULT 'full';
            ALTER TABLE snapshot_manifests ADD COLUMN base_version INTEGER;
        "#,
    },
];

/// Apply every pending migration and verify every applied checksum.
pub fn run(store: &Store) -> Result<(), MigrationError> {
    store.exec_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL,
            checksum TEXT NOT NULL
        )",
    )?;

    let applied = store.query_rows(
        "SELECT version, name, checksum FROM schema_migrations ORDER BY version",
        &[],
    )?;

    let mut applied_versions = Vec::with_capacity(applied.len());
    for row in applied {
        let version = row.first().and_then(Cell::as_i64).unwrap_or_default();
        let name = row
            .get(1)
            .and_then(Cell::as_str)
            .unwrap_or_default()
            .to_owned();
        let checksum = row
            .get(2)
            .and_then(Cell::as_str)
            .unwrap_or_default()
            .to_owned();
        applied_versions.push(version);

        match MIGRATIONS
            .iter()
            .find(|migration| migration.version == version)
        {
            Some(migration) => {
                let expected = checksum_of(migration.sql);
                if checksum != expected {
                    return Err(MigrationError::ChecksumMismatch { version, name });
                }
            }
            None => {
                let supported = MIGRATIONS.last().map(|item| item.version).unwrap_or(0);
                return Err(MigrationError::NewerSchema {
                    found: version,
                    supported,
                });
            }
        }
    }

    for migration in MIGRATIONS {
        if applied_versions.contains(&migration.version) {
            continue;
        }

        let checksum = checksum_of(migration.sql);
        store.transaction(|tx| {
            tx.exec_batch(migration.sql)?;
            tx.execute(
                "INSERT INTO schema_migrations(version, name, applied_at, checksum)
                 VALUES(?1, ?2, ?3, ?4)",
                &[
                    Value::Integer(migration.version),
                    Value::Text(migration.name),
                    Value::Text(&now_rfc3339()),
                    Value::Text(&checksum),
                ],
            )?;
            Ok(())
        })?;
    }

    Ok(())
}

fn checksum_of(sql: &str) -> String {
    let digest = Sha256::digest(sql.as_bytes());
    format!("sha256:{digest:x}")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use rand::RngCore;

    use super::{MIGRATIONS, MigrationError, run};
    use crate::ids;
    use crate::store::Store;

    fn temp_db() -> (std::path::PathBuf, Vec<u8>) {
        let dir = std::env::temp_dir().join(format!("membridge-migrations-{}", ids::ulid()));
        fs::create_dir_all(&dir).unwrap();
        let mut key = vec![0_u8; 32];
        rand::rng().fill_bytes(&mut key);
        (dir.join("test.db"), key)
    }

    #[test]
    fn applies_once_and_reopens_cleanly() {
        let (path, key) = temp_db();
        let store = Store::open_encrypted(&path, &key).unwrap();
        run(&store).unwrap();
        assert_eq!(
            store
                .query_i64("SELECT count(*) FROM schema_migrations", &[])
                .unwrap(),
            MIGRATIONS.len() as i64
        );
        store.close().unwrap();

        let reopened = Store::open_encrypted(&path, &key).unwrap();
        run(&reopened).unwrap();
        assert_eq!(
            reopened
                .query_i64("SELECT count(*) FROM schema_migrations", &[])
                .unwrap(),
            MIGRATIONS.len() as i64
        );
        reopened.close().unwrap();
    }

    #[test]
    fn rejects_a_changed_checksum() {
        let (path, key) = temp_db();
        let store = Store::open_encrypted(&path, &key).unwrap();
        run(&store).unwrap();
        store
            .execute(
                "UPDATE schema_migrations SET checksum = 'sha256:tampered' WHERE version = 1",
                &[],
            )
            .unwrap();

        match run(&store) {
            Err(MigrationError::ChecksumMismatch { version, .. }) => assert_eq!(version, 1),
            other => panic!("expected checksum failure, got {other:?}"),
        }
        store.close().unwrap();
    }
}
