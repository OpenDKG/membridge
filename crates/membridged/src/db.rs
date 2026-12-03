//! Production encrypted store: schema, memories, outbox jobs and audit events.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::fts;
use crate::ids;
use crate::jcs::{self, JcsError};
use crate::migrations::{self, MigrationError};
use crate::snapshot::{
    SnapshotError, SnapshotKind, SnapshotOperation, SnapshotRecord, VerifiedSnapshot,
};
use crate::store::{Cell, Store, StoreError, Value as SqlValue};
use crate::time::now_rfc3339;

const MAX_NAMESPACE: usize = 128;
const MAX_MEMORY_TYPE: usize = 64;
const MAX_TITLE: usize = 512;
const MAX_TAGS: usize = 64;
const MAX_TAG_LENGTH: usize = 64;
const MAX_DATA_BYTES: usize = 256 * 1024;
const MAX_SEARCH_TEXT: usize = 64 * 1024;
const MAX_QUERY_TEXT: usize = 4 * 1024;
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;

/// Visibility tier. `published` never implies public access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Local,
    Shared,
    Published,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Shared => "shared",
            Self::Published => "published",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "shared" => Some(Self::Shared),
            "published" => Some(Self::Published),
            _ => None,
        }
    }
}

/// Explicit uplift operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobOperation {
    Share,
    Publish,
}

impl JobOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Share => "share",
            Self::Publish => "publish",
        }
    }
}

/// Async job status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    Running,
    Polling,
    Blocked,
    Succeeded,
    Failed,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Polling => "polling",
            Self::Blocked => "blocked",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "polling" => Some(Self::Polling),
            "blocked" => Some(Self::Blocked),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Context Graph access policy expected by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExpectedAccessPolicy {
    Private,
    Public,
}

impl ExpectedAccessPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Public => "public",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "private" => Some(Self::Private),
            "public" => Some(Self::Public),
            _ => None,
        }
    }
}

/// Errors from the production store.
#[derive(Debug, Error)]
pub enum DbError {
    #[error(transparent)]
    Store(#[from] StoreError),

    #[error(transparent)]
    Migration(#[from] MigrationError),

    #[error(transparent)]
    Jcs(#[from] JcsError),

    #[error(transparent)]
    Serde(#[from] serde_json::Error),

    #[error(transparent)]
    Snapshot(#[from] SnapshotError),

    #[error("invalid input: {0}")]
    Invalid(String),

    #[error("memory {0} was not found")]
    MemoryNotFound(String),

    #[error("job {0} was not found")]
    JobNotFound(String),
}

/// A validated memory before insertion.
#[derive(Debug, Clone)]
pub struct NewMemory {
    pub namespace: String,
    pub memory_type: String,
    pub title: String,
    pub tags: Vec<String>,
    pub data: Value,
}

/// Where a search result came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemorySource {
    Local,
    Snapshot,
}

impl MemorySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Snapshot => "snapshot",
        }
    }
}

/// A stored memory or verified snapshot record returned to clients.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRecord {
    pub id: String,
    pub namespace: String,
    #[serde(rename = "type")]
    pub memory_type: String,
    pub title: String,
    pub tags: Vec<String>,
    pub visibility: Visibility,
    pub content_hash: String,
    pub created_at: String,
    pub updated_at: String,
    pub context_graph_id: Option<String>,
    pub ual: Option<String>,
    pub data: Value,
    pub source: MemorySource,
}

/// Local search filters.
#[derive(Debug, Clone, Default)]
pub struct FindQuery {
    pub namespace: Option<String>,
    pub memory_type: Option<String>,
    pub tags: Vec<String>,
    pub text: Option<String>,
    pub include_snapshots: bool,
    pub limit: Option<usize>,
}

/// Search result plus baseline freshness.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindPage {
    pub items: Vec<MemoryRecord>,
    pub rules_status: &'static str,
    pub total: usize,
}

/// A frozen share/publish request.
#[derive(Debug, Clone)]
pub struct NewJob {
    pub memory_id: String,
    pub operation: JobOperation,
    pub context_graph_id: String,
    pub expected_access_policy: Option<ExpectedAccessPolicy>,
    pub publish_epochs: Option<i64>,
}

/// Structured reason a job cannot contact or use a node yet.
#[derive(Debug, Clone)]
pub struct JobBlocker {
    pub code: &'static str,
    pub message: String,
}

/// Active snapshot records plus manifest status.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSnapshot {
    pub manifest: SnapshotStatus,
    pub records: Vec<SnapshotRecord>,
    pub rules_status: &'static str,
}

/// Active snapshot metadata for status output.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotStatus {
    pub snapshot_id: String,
    pub key_id: String,
    pub version: i64,
    pub issued_at: String,
    pub expires_at: String,
    pub record_count: i64,
    pub bundle_sha256: String,
    pub rules_status: &'static str,
    pub kind: SnapshotKind,
    pub base_version: Option<i64>,
}

/// A claimed outbox job handed to the worker.
#[derive(Debug, Clone)]
pub struct JobWork {
    pub job_id: String,
    pub memory_id: String,
    pub operation: JobOperation,
    pub context_graph_id: String,
    pub expected_access_policy: Option<ExpectedAccessPolicy>,
    pub publish_epochs: Option<i64>,
    pub payload_jsonld: String,
    pub remote_stage: String,
    pub ual: Option<String>,
    pub attempts: i64,
}

/// An outbox job as returned by `getJob`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRecord {
    pub job_id: String,
    pub memory_id: String,
    pub operation: JobOperation,
    pub context_graph_id: String,
    pub stage: String,
    pub status: JobStatus,
    pub ual: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub retryable: bool,
    pub attempts: i64,
    pub updated_at: String,
}

impl JobRecord {
    pub fn accepted(&self, deduplicated: bool) -> JobAccepted {
        JobAccepted {
            job_id: self.job_id.clone(),
            operation: self.operation,
            status: self.status,
            state: JobState {
                code: self
                    .error_code
                    .clone()
                    .unwrap_or_else(|| "queued".to_owned()),
                message: self
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "job is queued for the outbox worker".to_owned()),
                retryable: self.retryable,
            },
            deduplicated,
        }
    }
}

/// Short response returned by `share` and `publish`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobAccepted {
    pub job_id: String,
    pub operation: JobOperation,
    pub status: JobStatus,
    pub state: JobState,
    pub deduplicated: bool,
}

/// Structured job state for clients that do not poll `getJob`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobState {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

/// Result of pruning old local history and compacting the database.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    pub cutoff: String,
    pub deleted_audit_events: usize,
    pub deleted_outbox_jobs: usize,
    pub deleted_inactive_snapshot_records: usize,
    pub vacuumed: bool,
}

/// Result of enqueueing a job.
#[derive(Debug, Clone)]
pub struct EnqueueOutcome {
    pub job: JobRecord,
    pub deduplicated: bool,
}

enum OwnedParam {
    Text(String),
    Integer(i64),
}

impl OwnedParam {
    fn as_sql(&self) -> SqlValue<'_> {
        match self {
            Self::Text(text) => SqlValue::Text(text),
            Self::Integer(number) => SqlValue::Integer(*number),
        }
    }
}

fn sql_values(params: &[OwnedParam]) -> Vec<SqlValue<'_>> {
    params.iter().map(OwnedParam::as_sql).collect()
}

/// Encrypted production database.
pub struct Database {
    store: Store,
}

// The raw SQLite handle is accessed only through this owner. The daemon wraps
// the database in a mutex, and the connection is opened with FULLMUTEX.
unsafe impl Send for Database {}

impl Database {
    /// Open, enable WAL/foreign keys, and bring the schema up to date.
    pub fn open(path: impl AsRef<Path>, key: &[u8]) -> Result<Self, DbError> {
        let store = Store::open_encrypted(path, key)?;
        store.exec_batch("PRAGMA foreign_keys=ON")?;
        store.query_text("PRAGMA journal_mode=WAL", &[])?;
        store.exec_batch("PRAGMA synchronous=NORMAL")?;
        migrations::run(&store)?;
        Ok(Self { store })
    }

    pub fn remember(&self, input: NewMemory) -> Result<MemoryRecord, DbError> {
        let NewMemory {
            namespace,
            memory_type,
            title,
            tags,
            data,
        } = validate_memory(input)?;

        let hash_payload = json!({
            "data": data,
            "namespace": namespace,
            "tags": tags,
            "title": title,
            "type": memory_type,
        });
        let content_hash = jcs::content_hash(&hash_payload)?;

        let id = ids::prefixed("mb_");
        let now = now_rfc3339();
        let tags_json = serde_json::to_string(&tags).expect("string vector serializes");
        let data_json = serde_json::to_string(&data).expect("JSON value serializes");
        let search_text = build_search_text(&title, &tags, &data);
        let audit_metadata = json!({
            "namespace": namespace,
            "type": memory_type,
        })
        .to_string();

        let record = MemoryRecord {
            id: id.clone(),
            namespace,
            memory_type,
            title,
            tags,
            visibility: Visibility::Local,
            content_hash,
            created_at: now.clone(),
            updated_at: now,
            context_graph_id: None,
            ual: None,
            data,
            source: MemorySource::Local,
        };

        self.store.transaction(|tx| {
            tx.execute(
                "INSERT INTO memories(
                    id, namespace, type, title, tags_json, data_json, search_text,
                    content_hash, visibility, context_graph_id, ual, created_at, updated_at
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, ?10, ?11)",
                &[
                    SqlValue::Text(&record.id),
                    SqlValue::Text(&record.namespace),
                    SqlValue::Text(&record.memory_type),
                    SqlValue::Text(&record.title),
                    SqlValue::Text(&tags_json),
                    SqlValue::Text(&data_json),
                    SqlValue::Text(&search_text),
                    SqlValue::Text(&record.content_hash),
                    SqlValue::Text(record.visibility.as_str()),
                    SqlValue::Text(&record.created_at),
                    SqlValue::Text(&record.updated_at),
                ],
            )?;

            for tag in &record.tags {
                tx.execute(
                    "INSERT INTO memory_tags(memory_id, tag) VALUES(?1, ?2)",
                    &[SqlValue::Text(&record.id), SqlValue::Text(tag)],
                )?;
            }

            insert_audit(tx, "sdk", "remember", Some(&record.id), &audit_metadata)?;
            Ok(())
        })?;

        Ok(record)
    }

    /// Search local memories with escaped FTS5 text and exact tag filters.
    pub fn find(&self, query: FindQuery) -> Result<FindPage, DbError> {
        let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let namespace = validate_optional(&query.namespace, MAX_NAMESPACE, "namespace")?;
        let memory_type = validate_optional(&query.memory_type, MAX_MEMORY_TYPE, "type")?;
        let text = validate_optional(&query.text, MAX_QUERY_TEXT, "text")?;

        if query.tags.len() > MAX_TAGS {
            return Err(DbError::Invalid(format!(
                "at most {MAX_TAGS} tags may be filtered"
            )));
        }
        let mut tags = Vec::with_capacity(query.tags.len());
        for tag in &query.tags {
            let tag = tag.trim();
            if tag.is_empty() || tag.chars().count() > MAX_TAG_LENGTH {
                return Err(DbError::Invalid(
                    "tag filters must be 1..=64 characters".to_owned(),
                ));
            }
            tags.push(tag.to_owned());
        }

        let mut from = String::from(" FROM memories m");
        let mut predicates = vec!["m.deleted_at IS NULL".to_owned()];
        let mut params: Vec<OwnedParam> = Vec::new();

        if let Some(escaped) = text.as_deref().and_then(fts::escape) {
            from.push_str(" JOIN memories_fts ON memories_fts.rowid = m.rowid");
            predicates.push("memories_fts MATCH ?".to_owned());
            params.push(OwnedParam::Text(escaped));
        }
        if let Some(namespace) = &namespace {
            predicates.push("m.namespace = ?".to_owned());
            params.push(OwnedParam::Text(namespace.clone()));
        }
        if let Some(memory_type) = &memory_type {
            predicates.push("m.type = ?".to_owned());
            params.push(OwnedParam::Text(memory_type.clone()));
        }
        for tag in tags {
            predicates.push(
                "EXISTS (SELECT 1 FROM memory_tags mt WHERE mt.memory_id = m.id AND mt.tag = ?)"
                    .to_owned(),
            );
            params.push(OwnedParam::Text(tag));
        }

        let where_sql = format!(" WHERE {}", predicates.join(" AND "));
        let count_sql = format!("SELECT count(*){from}{where_sql}");
        let total = self
            .store
            .query_i64(&count_sql, &sql_values(&params))?
            .max(0) as usize;

        let rows_sql = format!(
            "SELECT m.id, m.namespace, m.type, m.title, m.tags_json, m.data_json, \
                    m.content_hash, m.visibility, m.context_graph_id, m.ual, \
                    m.created_at, m.updated_at{from}{where_sql} \
             ORDER BY m.created_at DESC, m.id DESC LIMIT ?"
        );
        params.push(OwnedParam::Integer(limit as i64));
        let rows = self.store.query_rows(&rows_sql, &sql_values(&params))?;

        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            items.push(memory_from_row(&row)?);
        }

        let mut total = total;
        if query.include_snapshots
            && let Some(snapshot) = self.active_snapshot_bundle()?
        {
            let mut snapshot_items = Vec::new();
            for record in &snapshot.records {
                let item = snapshot_item(record, &snapshot.manifest)?;
                if snapshot_matches(
                    &item,
                    namespace.as_deref(),
                    memory_type.as_deref(),
                    &query.tags,
                    text.as_deref(),
                ) {
                    snapshot_items.push(item);
                }
            }
            total += snapshot_items.len();
            items.extend(snapshot_items);
        }

        items.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        items.truncate(limit);

        Ok(FindPage {
            items,
            rules_status: self.rules_status()?,
            total,
        })
    }

    /// Fetch one memory by ID.
    pub fn get_memory(&self, id: &str) -> Result<Option<MemoryRecord>, DbError> {
        let rows = self.store.query_rows(
            "SELECT id, namespace, type, title, tags_json, data_json, content_hash, \
                    visibility, context_graph_id, ual, created_at, updated_at \
             FROM memories WHERE id = ?1 AND deleted_at IS NULL",
            &[SqlValue::Text(id)],
        )?;
        match rows.first() {
            Some(row) => Ok(Some(memory_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Return an existing job for an idempotency key.
    pub fn find_job_by_idempotency(
        &self,
        idempotency_key: &str,
    ) -> Result<Option<JobRecord>, DbError> {
        let rows = self.store.query_rows(
            "SELECT job_id, memory_id, operation, context_graph_id, remote_stage, status, \
                    ual, error_code, error_message, retryable, attempts, updated_at \
             FROM outbox_jobs WHERE idempotency_key = ?1",
            &[SqlValue::Text(idempotency_key)],
        )?;
        match rows.first() {
            Some(row) => Ok(Some(job_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Enqueue a share or publish job with a frozen payload.
    pub fn enqueue_job(
        &self,
        request: NewJob,
        idempotency_key: &str,
        blocker: Option<JobBlocker>,
    ) -> Result<EnqueueOutcome, DbError> {
        if let Some(existing) = self.find_job_by_idempotency(idempotency_key)? {
            return Ok(EnqueueOutcome {
                job: existing,
                deduplicated: true,
            });
        }

        let memory = self
            .get_memory(&request.memory_id)?
            .ok_or_else(|| DbError::MemoryNotFound(request.memory_id.clone()))?;
        let context_graph_id = validate_context_graph_id(&request.context_graph_id)?;
        if request.operation == JobOperation::Share && request.publish_epochs.is_some() {
            return Err(DbError::Invalid(
                "publishEpochs is only valid for publish".to_owned(),
            ));
        }
        if let Some(epochs) = request.publish_epochs
            && !(1..=1_000).contains(&epochs)
        {
            return Err(DbError::Invalid(
                "publishEpochs must be between 1 and 1000".to_owned(),
            ));
        }

        let payload = json!({
            "@context": {
                "mb": "https://membridge.dev/ns/v1#",
                "schema": "https://schema.org/"
            },
            "@type": "mb:Memory",
            "@id": format!("urn:membridge:memory:{}", memory.id),
            "mb:mappingVersion": "membridge-local-v1",
            "mb:contentHash": memory.content_hash,
            "mb:namespace": memory.namespace,
            "mb:memoryType": memory.memory_type,
            "mb:tags": memory.tags,
            "schema:name": memory.title,
            "mb:data": memory.data,
            "mb:targetContextGraph": context_graph_id,
            "mb:operation": request.operation.as_str(),
            "mb:expectedAccessPolicy": request.expected_access_policy.map(ExpectedAccessPolicy::as_str),
            "mb:publishEpochs": request.publish_epochs,
        });
        let payload_jsonld = serde_json::to_string(&payload).expect("JSON payload serializes");

        let now = now_rfc3339();
        let job_id = ids::prefixed("job_");
        let status = if blocker.is_some() {
            JobStatus::Blocked
        } else {
            JobStatus::Queued
        };
        let error_code = blocker.as_ref().map(|reason| reason.code.to_owned());
        let error_message = blocker.as_ref().map(|reason| reason.message.clone());
        let retryable = blocker.is_some();
        let audit_metadata = json!({
            "jobId": job_id,
            "operation": request.operation.as_str(),
            "status": status.as_str(),
            "errorCode": error_code,
        })
        .to_string();

        let insert = self.store.transaction(|tx| {
            tx.execute(
                "INSERT INTO outbox_jobs(
                    job_id, memory_id, operation, context_graph_id, expected_access_policy,
                    publish_epochs, idempotency_key, payload_jsonld, remote_stage, status,
                    error_code, error_message, retryable, attempts, created_at, updated_at
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'queued', ?9, ?10, ?11, ?12, 0, ?13, ?13)",
                &[
                    SqlValue::Text(&job_id),
                    SqlValue::Text(&request.memory_id),
                    SqlValue::Text(request.operation.as_str()),
                    SqlValue::Text(&context_graph_id),
                    match request.expected_access_policy {
                        Some(policy) => SqlValue::Text(policy.as_str()),
                        None => SqlValue::Null,
                    },
                    match request.publish_epochs {
                        Some(epochs) => SqlValue::Integer(epochs),
                        None => SqlValue::Null,
                    },
                    SqlValue::Text(idempotency_key),
                    SqlValue::Text(&payload_jsonld),
                    SqlValue::Text(status.as_str()),
                    match error_code.as_deref() {
                        Some(code) => SqlValue::Text(code),
                        None => SqlValue::Null,
                    },
                    match error_message.as_deref() {
                        Some(message) => SqlValue::Text(message),
                        None => SqlValue::Null,
                    },
                    SqlValue::Integer(i64::from(retryable)),
                    SqlValue::Text(&now),
                ],
            )?;
            insert_audit(
                tx,
                "sdk",
                request.operation.as_str(),
                Some(&job_id),
                &audit_metadata,
            )?;
            Ok(())
        });

        match insert {
            Ok(()) => {
                let job = self
                    .get_job(&job_id)?
                    .ok_or_else(|| DbError::JobNotFound(job_id.clone()))?;
                Ok(EnqueueOutcome {
                    job,
                    deduplicated: false,
                })
            }
            Err(error) if is_unique_violation(&error) => {
                let existing = self
                    .find_job_by_idempotency(idempotency_key)?
                    .ok_or(DbError::Store(error))?;
                Ok(EnqueueOutcome {
                    job: existing,
                    deduplicated: true,
                })
            }
            Err(error) => Err(DbError::Store(error)),
        }
    }

    /// Fetch one outbox job.
    pub fn get_job(&self, job_id: &str) -> Result<Option<JobRecord>, DbError> {
        let rows = self.store.query_rows(
            "SELECT job_id, memory_id, operation, context_graph_id, remote_stage, status, \
                    ual, error_code, error_message, retryable, attempts, updated_at \
             FROM outbox_jobs WHERE job_id = ?1",
            &[SqlValue::Text(job_id)],
        )?;
        match rows.first() {
            Some(row) => Ok(Some(job_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Claim the next queued or retryable job for the single worker.
    pub fn claim_next_job(&self) -> Result<Option<JobWork>, DbError> {
        let now = now_rfc3339();
        let rows = self.store.query_rows(
            "SELECT job_id, memory_id, operation, context_graph_id, expected_access_policy, \
                    publish_epochs, payload_jsonld, remote_stage, ual, attempts \
             FROM outbox_jobs \
             WHERE status IN ('queued', 'blocked') \
               AND (next_retry_at IS NULL OR next_retry_at <= ?1) \
             ORDER BY created_at ASC LIMIT 1",
            &[SqlValue::Text(&now)],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let mut work = job_work_from_row(row)?;

        let changed = self.store.execute(
            "UPDATE outbox_jobs \
             SET status = 'running', attempts = attempts + 1, next_retry_at = NULL, updated_at = ?2 \
             WHERE job_id = ?1 AND status IN ('queued', 'blocked')",
            &[SqlValue::Text(&work.job_id), SqlValue::Text(&now)],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        work.attempts += 1;
        Ok(Some(work))
    }

    /// Persist a completed state-machine step before calling the next route.
    pub fn update_job_stage(
        &self,
        job_id: &str,
        stage: &str,
        remote_asset_id: Option<&str>,
    ) -> Result<(), DbError> {
        self.store.execute(
            "UPDATE outbox_jobs \
             SET remote_stage = ?2, remote_asset_id = COALESCE(?3, remote_asset_id), \
                 status = 'running', updated_at = ?4 \
             WHERE job_id = ?1",
            &[
                SqlValue::Text(job_id),
                SqlValue::Text(stage),
                match remote_asset_id {
                    Some(asset) => SqlValue::Text(asset),
                    None => SqlValue::Null,
                },
                SqlValue::Text(&now_rfc3339()),
            ],
        )?;
        Ok(())
    }

    /// Keep a job durable and retry it after `retry_after_secs`.
    pub fn block_job(
        &self,
        job_id: &str,
        code: &str,
        message: &str,
        retry_after_secs: u64,
    ) -> Result<(), DbError> {
        self.store.execute(
            "UPDATE outbox_jobs \
             SET status = 'blocked', error_code = ?2, error_message = ?3, retryable = 1, \
                 next_retry_at = ?4, updated_at = ?5 \
             WHERE job_id = ?1",
            &[
                SqlValue::Text(job_id),
                SqlValue::Text(code),
                SqlValue::Text(message),
                SqlValue::Text(&crate::time::rfc3339_after_secs(retry_after_secs)),
                SqlValue::Text(&now_rfc3339()),
            ],
        )?;
        Ok(())
    }

    /// Mark a job failed without another automatic attempt.
    pub fn fail_job(&self, job_id: &str, code: &str, message: &str) -> Result<(), DbError> {
        self.store.execute(
            "UPDATE outbox_jobs \
             SET status = 'failed', error_code = ?2, error_message = ?3, retryable = 0, \
                 next_retry_at = NULL, updated_at = ?4 \
             WHERE job_id = ?1",
            &[
                SqlValue::Text(job_id),
                SqlValue::Text(code),
                SqlValue::Text(message),
                SqlValue::Text(&now_rfc3339()),
            ],
        )?;
        Ok(())
    }

    /// Mark a job succeeded and move the memory to its new tier.
    pub fn complete_job(
        &self,
        job_id: &str,
        ual: Option<&str>,
        visibility: Visibility,
    ) -> Result<(), DbError> {
        let rows = self.store.query_rows(
            "SELECT memory_id, context_graph_id, operation FROM outbox_jobs WHERE job_id = ?1",
            &[SqlValue::Text(job_id)],
        )?;
        let row = rows
            .first()
            .ok_or_else(|| DbError::JobNotFound(job_id.to_owned()))?;
        let memory_id = text_at(row, 0)?;
        let context_graph_id = text_at(row, 1)?;
        let operation = text_at(row, 2)?;
        let now = now_rfc3339();
        let audit_metadata = json!({
            "jobId": job_id,
            "operation": operation,
            "visibility": visibility.as_str(),
            "ual": ual,
        })
        .to_string();

        self.store.transaction(|tx| {
            tx.execute(
                "UPDATE outbox_jobs \
                 SET status = 'succeeded', remote_stage = 'completed', \
                     ual = ?2, error_code = NULL, error_message = NULL, retryable = 0, \
                     next_retry_at = NULL, updated_at = ?3 \
                 WHERE job_id = ?1",
                &[
                    SqlValue::Text(job_id),
                    match ual {
                        Some(ual) => SqlValue::Text(ual),
                        None => SqlValue::Null,
                    },
                    SqlValue::Text(&now),
                ],
            )?;
            tx.execute(
                "UPDATE memories \
                 SET visibility = ?2, context_graph_id = ?3, ual = COALESCE(?4, ual), updated_at = ?5 \
                 WHERE id = ?1",
                &[
                    SqlValue::Text(&memory_id),
                    SqlValue::Text(visibility.as_str()),
                    SqlValue::Text(&context_graph_id),
                    match ual {
                        Some(ual) => SqlValue::Text(ual),
                        None => SqlValue::Null,
                    },
                    SqlValue::Text(&now),
                ],
            )?;
            insert_audit(tx, "daemon", "job_completed", Some(job_id), &audit_metadata)?;
            Ok(())
        })?;
        Ok(())
    }

    /// Reset jobs that were running when the process stopped.
    pub fn requeue_running_jobs(&self) -> Result<usize, DbError> {
        let changed = self.store.execute(
            "UPDATE outbox_jobs SET status = 'queued', updated_at = ?1 WHERE status = 'running'",
            &[SqlValue::Text(&now_rfc3339())],
        )?;
        Ok(changed)
    }

    /// Verify-apply a signed snapshot atomically.
    pub fn apply_snapshot(&self, snapshot: &VerifiedSnapshot) -> Result<(), DbError> {
        let active = self.active_snapshot()?;
        if snapshot.manifest.kind == SnapshotKind::Delta {
            let Some(active) = &active else {
                return Err(SnapshotError::DeltaBase {
                    expected: snapshot.manifest.base_version.unwrap_or(0),
                    actual: 0,
                }
                .into());
            };
            let expected = snapshot.manifest.base_version.unwrap_or(0);
            if expected != active.version {
                return Err(SnapshotError::DeltaBase {
                    expected,
                    actual: active.version,
                }
                .into());
            }
        }

        let max_version = self.store.query_i64(
            "SELECT COALESCE(MAX(version), 0) FROM snapshot_manifests",
            &[],
        )?;
        if snapshot.manifest.version <= max_version {
            return Err(SnapshotError::Rollback {
                found: snapshot.manifest.version,
                active: max_version,
            }
            .into());
        }

        let now = now_rfc3339();
        let manifest = &snapshot.manifest;
        let audit_metadata = json!({
            "snapshotId": manifest.snapshot_id,
            "version": manifest.version,
            "kind": manifest.kind.as_str(),
            "baseVersion": manifest.base_version,
            "keyId": manifest.key_id,
            "bundleSha256": snapshot.bundle_sha256,
        })
        .to_string();
        let active_snapshot_id = active.as_ref().map(|active| active.snapshot_id.clone());

        self.store.transaction(|tx| {
            tx.execute(
                "INSERT INTO snapshot_manifests(
                    snapshot_id, key_id, version, issued_at, expires_at, record_count,
                    signature, bundle_sha256, verified_at, active, kind, base_version
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11)",
                &[
                    SqlValue::Text(&manifest.snapshot_id),
                    SqlValue::Text(&manifest.key_id),
                    SqlValue::Integer(manifest.version),
                    SqlValue::Text(&manifest.issued_at),
                    SqlValue::Text(&manifest.expires_at),
                    SqlValue::Integer(manifest.record_count as i64),
                    SqlValue::Text(&snapshot.signature),
                    SqlValue::Text(&snapshot.bundle_sha256),
                    SqlValue::Text(&now),
                    SqlValue::Text(manifest.kind.as_str()),
                    match manifest.base_version {
                        Some(version) => SqlValue::Integer(version),
                        None => SqlValue::Null,
                    },
                ],
            )?;

            if manifest.kind == SnapshotKind::Delta {
                let Some(active_snapshot_id) = active_snapshot_id.as_deref() else {
                    return Err(StoreError::Sqlite {
                        code: 1,
                        message: "delta snapshot has no active base".to_owned(),
                    });
                };
                tx.execute(
                    "INSERT INTO snapshot_records(snapshot_id, record_id, type, key, data_json) \
                     SELECT ?1, record_id, type, key, data_json FROM snapshot_records \
                     WHERE snapshot_id = ?2",
                    &[
                        SqlValue::Text(&manifest.snapshot_id),
                        SqlValue::Text(active_snapshot_id),
                    ],
                )?;
            }

            for record in &snapshot.records {
                if manifest.kind == SnapshotKind::Delta
                    && record.operation == SnapshotOperation::Delete
                {
                    tx.execute(
                        "DELETE FROM snapshot_records WHERE snapshot_id = ?1 AND record_id = ?2",
                        &[
                            SqlValue::Text(&manifest.snapshot_id),
                            SqlValue::Text(&record.record_id),
                        ],
                    )?;
                    continue;
                }

                let data_json =
                    serde_json::to_string(&record.data).expect("snapshot data serializes");
                if manifest.kind == SnapshotKind::Delta {
                    tx.execute(
                        "INSERT INTO snapshot_records(snapshot_id, record_id, type, key, data_json) \
                         VALUES(?1, ?2, ?3, ?4, ?5) \
                         ON CONFLICT(snapshot_id, record_id) DO UPDATE SET \
                             type = excluded.type, key = excluded.key, data_json = excluded.data_json",
                        &[
                            SqlValue::Text(&manifest.snapshot_id),
                            SqlValue::Text(&record.record_id),
                            SqlValue::Text(&record.record_type),
                            SqlValue::Text(&record.key),
                            SqlValue::Text(&data_json),
                        ],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO snapshot_records(snapshot_id, record_id, type, key, data_json) \
                         VALUES(?1, ?2, ?3, ?4, ?5)",
                        &[
                            SqlValue::Text(&manifest.snapshot_id),
                            SqlValue::Text(&record.record_id),
                            SqlValue::Text(&record.record_type),
                            SqlValue::Text(&record.key),
                            SqlValue::Text(&data_json),
                        ],
                    )?;
                }
            }

            tx.execute(
                "UPDATE snapshot_manifests SET active = 0 WHERE active = 1",
                &[],
            )?;
            tx.execute(
                "UPDATE snapshot_manifests SET active = 1 WHERE snapshot_id = ?1",
                &[SqlValue::Text(&manifest.snapshot_id)],
            )?;
            // Keep snapshot_manifests rows for monotonic anti-rollback, but
            // drop superseded record bodies so repeated updates stay compact.
            tx.execute(
                "DELETE FROM snapshot_records WHERE snapshot_id != ?1",
                &[SqlValue::Text(&manifest.snapshot_id)],
            )?;
            insert_audit(
                tx,
                "daemon",
                "snapshot_apply",
                Some(&manifest.snapshot_id),
                &audit_metadata,
            )?;
            Ok(())
        })?;
        Ok(())
    }

    /// Prune old audit events, terminal outbox jobs, and inactive snapshot records.
    ///
    /// Local memories and active snapshot records are never deleted by pruning.
    pub fn prune(&self, retain_days: u64, vacuum: bool) -> Result<PruneReport, DbError> {
        let cutoff = crate::time::rfc3339_before_secs(retain_days.saturating_mul(86_400));
        self.prune_before(&cutoff, vacuum)
    }

    /// Prune rows older than an explicit RFC 3339 UTC cutoff timestamp.
    pub fn prune_before(&self, cutoff: &str, vacuum: bool) -> Result<PruneReport, DbError> {
        let (deleted_audit_events, deleted_outbox_jobs, deleted_inactive_snapshot_records) =
            self.store.transaction(|tx| {
                let audits = tx.execute(
                    "DELETE FROM audit_events WHERE timestamp < ?1",
                    &[SqlValue::Text(cutoff)],
                )?;
                let jobs = tx.execute(
                    "DELETE FROM outbox_jobs \
                     WHERE status IN ('succeeded', 'failed') AND updated_at < ?1",
                    &[SqlValue::Text(cutoff)],
                )?;
                let snapshots = tx.execute(
                    "DELETE FROM snapshot_records \
                     WHERE snapshot_id NOT IN (SELECT snapshot_id FROM snapshot_manifests WHERE active = 1)",
                    &[],
                )?;
                let metadata = json!({
                    "cutoff": cutoff,
                    "deletedAuditEvents": audits,
                    "deletedOutboxJobs": jobs,
                    "deletedInactiveSnapshotRecords": snapshots,
                    "vacuum": vacuum,
                })
                .to_string();
                insert_audit(tx, "daemon", "prune", None, &metadata)?;
                Ok((audits, jobs, snapshots))
            })?;

        self.checkpoint()?;
        if vacuum {
            self.store.exec_batch("VACUUM")?;
            self.checkpoint()?;
        }

        Ok(PruneReport {
            cutoff: cutoff.to_owned(),
            deleted_audit_events,
            deleted_outbox_jobs,
            deleted_inactive_snapshot_records,
            vacuumed: vacuum,
        })
    }

    /// Flush the WAL so the encrypted database file is self-contained.
    pub fn checkpoint(&self) -> Result<(), DbError> {
        self.store
            .query_rows("PRAGMA wal_checkpoint(TRUNCATE)", &[])?;
        Ok(())
    }

    /// Current applied schema version.
    pub fn schema_version(&self) -> Result<i64, DbError> {
        Ok(self.store.query_i64(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            &[],
        )?)
    }

    /// Freshness of the active verified rule set.
    pub fn rules_status(&self) -> Result<&'static str, DbError> {
        let rows = self.store.query_rows(
            "SELECT expires_at FROM snapshot_manifests WHERE active = 1 LIMIT 1",
            &[],
        )?;
        let Some(row) = rows.first() else {
            return Ok("stale");
        };
        let expires_at = row.first().and_then(Cell::as_str).unwrap_or_default();
        if expires_at <= now_rfc3339().as_str() {
            Ok("stale")
        } else {
            Ok("fresh")
        }
    }

    /// Active snapshot metadata for status commands.
    pub fn active_snapshot(&self) -> Result<Option<SnapshotStatus>, DbError> {
        let rows = self.store.query_rows(
            "SELECT m.snapshot_id, m.key_id, m.version, m.issued_at, m.expires_at, \
                    m.bundle_sha256, m.kind, m.base_version, \
                    (SELECT count(*) FROM snapshot_records r WHERE r.snapshot_id = m.snapshot_id) \
             FROM snapshot_manifests m WHERE m.active = 1 LIMIT 1",
            &[],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let kind = row
            .get(6)
            .and_then(Cell::as_str)
            .and_then(SnapshotKind::parse)
            .unwrap_or(SnapshotKind::Full);
        Ok(Some(SnapshotStatus {
            snapshot_id: text_at(row, 0)?,
            key_id: text_at(row, 1)?,
            version: row.get(2).and_then(Cell::as_i64).unwrap_or(0),
            issued_at: text_at(row, 3)?,
            expires_at: text_at(row, 4)?,
            record_count: row.get(8).and_then(Cell::as_i64).unwrap_or(0),
            bundle_sha256: text_at(row, 5)?,
            rules_status: self.rules_status()?,
            kind,
            base_version: row.get(7).and_then(Cell::as_i64),
        }))
    }

    /// Active snapshot plus all verified records, for offline baseline reads.
    pub fn active_snapshot_bundle(&self) -> Result<Option<ActiveSnapshot>, DbError> {
        let Some(manifest) = self.active_snapshot()? else {
            return Ok(None);
        };
        let rows = self.store.query_rows(
            "SELECT record_id, type, key, data_json FROM snapshot_records \
             WHERE snapshot_id = ?1 ORDER BY record_id",
            &[SqlValue::Text(&manifest.snapshot_id)],
        )?;
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let data_json = text_at(&row, 3)?;
            records.push(SnapshotRecord {
                record_id: text_at(&row, 0)?,
                record_type: text_at(&row, 1)?,
                key: text_at(&row, 2)?,
                data: serde_json::from_str(&data_json)?,
                operation: SnapshotOperation::Upsert,
            });
        }
        Ok(Some(ActiveSnapshot {
            rules_status: manifest.rules_status,
            manifest,
            records,
        }))
    }

    /// Append an audit event. Metadata must not contain secrets or memory data.
    pub fn record_audit(
        &self,
        actor: &str,
        action: &str,
        target_id: Option<&str>,
        metadata: Value,
    ) -> Result<(), DbError> {
        let encoded = serde_json::to_string(&metadata).expect("audit metadata serializes");
        insert_audit(&self.store, actor, action, target_id, &encoded)?;
        Ok(())
    }
}

/// Stable idempotency key for a share/publish request.
pub fn idempotency_key(request: &NewJob) -> String {
    let payload = json!({
        "contextGraphId": request.context_graph_id,
        "expectedAccessPolicy": request.expected_access_policy.map(ExpectedAccessPolicy::as_str),
        "memoryId": request.memory_id,
        "operation": request.operation.as_str(),
        "publishEpochs": request.publish_epochs,
    });
    let canonical = jcs::canonicalize(&payload).expect("idempotency payload is canonical");
    let digest = Sha256::digest(canonical.as_bytes());
    format!("sha256:{digest:x}")
}

fn insert_audit(
    store: &Store,
    actor: &str,
    action: &str,
    target_id: Option<&str>,
    metadata_json: &str,
) -> Result<(), StoreError> {
    store.execute(
        "INSERT INTO audit_events(event_id, timestamp, actor, action, target_id, metadata_json)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        &[
            SqlValue::Text(&ids::prefixed("evt_")),
            SqlValue::Text(&now_rfc3339()),
            SqlValue::Text(actor),
            SqlValue::Text(action),
            match target_id {
                Some(id) => SqlValue::Text(id),
                None => SqlValue::Null,
            },
            SqlValue::Text(metadata_json),
        ],
    )?;
    Ok(())
}

fn validate_memory(input: NewMemory) -> Result<NewMemory, DbError> {
    let namespace = input.namespace.trim().to_owned();
    let memory_type = input.memory_type.trim().to_owned();
    let title = input.title.trim().to_owned();

    validate_required(&namespace, MAX_NAMESPACE, "namespace")?;
    validate_required(&memory_type, MAX_MEMORY_TYPE, "type")?;
    validate_required(&title, MAX_TITLE, "title")?;

    if let Value::Object(_) = input.data {
        // expected shape
    } else {
        return Err(DbError::Invalid("data must be a JSON object".to_owned()));
    }
    let data_json = serde_json::to_string(&input.data).expect("JSON value serializes");
    if data_json.len() > MAX_DATA_BYTES {
        return Err(DbError::Invalid(format!(
            "data must be at most {MAX_DATA_BYTES} bytes"
        )));
    }

    if input.tags.len() > MAX_TAGS {
        return Err(DbError::Invalid(format!(
            "at most {MAX_TAGS} tags are allowed"
        )));
    }
    let mut tags = Vec::with_capacity(input.tags.len());
    for raw in input.tags {
        let tag = raw.trim().to_owned();
        validate_required(&tag, MAX_TAG_LENGTH, "tag")?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }

    Ok(NewMemory {
        namespace,
        memory_type,
        title,
        tags,
        data: input.data,
    })
}

fn validate_required(value: &str, max_chars: usize, field: &str) -> Result<(), DbError> {
    let length = value.chars().count();
    if length == 0 {
        return Err(DbError::Invalid(format!("{field} must not be empty")));
    }
    if length > max_chars {
        return Err(DbError::Invalid(format!(
            "{field} must be at most {max_chars} characters"
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(DbError::Invalid(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(())
}

fn validate_optional(
    value: &Option<String>,
    max_chars: usize,
    field: &str,
) -> Result<Option<String>, DbError> {
    let Some(value) = value.as_deref() else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    validate_required(value, max_chars, field)?;
    Ok(Some(value.to_owned()))
}

fn validate_context_graph_id(value: &str) -> Result<String, DbError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > MAX_NAMESPACE {
        return Err(DbError::Invalid(
            "contextGraphId must be 1..=128 characters".to_owned(),
        ));
    }
    if value.starts_with("did:") {
        return Err(DbError::Invalid(
            "contextGraphId must be a bare ID, not a DID URI".to_owned(),
        ));
    }
    if !value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(DbError::Invalid(
            "contextGraphId may contain only letters, digits, '-', '_' and '.'".to_owned(),
        ));
    }
    Ok(value.to_owned())
}

fn build_search_text(title: &str, tags: &[String], data: &Value) -> String {
    let mut output = String::new();
    output.push_str(title);
    output.push(' ');
    output.push_str(&tags.join(" "));
    output.push(' ');
    flatten_search(data, &mut output);

    if output.len() > MAX_SEARCH_TEXT {
        let mut end = MAX_SEARCH_TEXT;
        while end > 0 && !output.is_char_boundary(end) {
            end -= 1;
        }
        output.truncate(end);
    }
    output
}

fn flatten_search(value: &Value, output: &mut String) {
    match value {
        Value::Null => {}
        Value::Bool(flag) => {
            output.push_str(if *flag { "true" } else { "false" });
            output.push(' ');
        }
        Value::Number(number) => {
            output.push_str(&number.to_string());
            output.push(' ');
        }
        Value::String(text) => {
            output.push_str(text);
            output.push(' ');
        }
        Value::Array(items) => {
            for item in items {
                flatten_search(item, output);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                output.push_str(key);
                output.push(' ');
                flatten_search(item, output);
            }
        }
    }
}

fn memory_from_row(row: &[Cell]) -> Result<MemoryRecord, DbError> {
    let visibility = row
        .get(7)
        .and_then(Cell::as_str)
        .and_then(Visibility::parse)
        .ok_or_else(|| DbError::Invalid("stored visibility is invalid".to_owned()))?;
    let tags_json = text_at(row, 4)?;
    let tags: Vec<String> = serde_json::from_str(&tags_json)?;
    let data_json = text_at(row, 5)?;
    let data: Value = serde_json::from_str(&data_json)?;

    Ok(MemoryRecord {
        id: text_at(row, 0)?,
        namespace: text_at(row, 1)?,
        memory_type: text_at(row, 2)?,
        title: text_at(row, 3)?,
        tags,
        visibility,
        content_hash: text_at(row, 6)?,
        context_graph_id: optional_text_at(row, 8),
        ual: optional_text_at(row, 9),
        created_at: text_at(row, 10)?,
        updated_at: text_at(row, 11)?,
        data,
        source: MemorySource::Local,
    })
}

fn snapshot_item(
    record: &SnapshotRecord,
    manifest: &SnapshotStatus,
) -> Result<MemoryRecord, DbError> {
    let data = record.data.clone();
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&record.key)
        .to_owned();
    let tags = data
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let hash_payload = json!({
        "snapshotId": manifest.snapshot_id,
        "recordId": record.record_id,
        "type": record.record_type,
        "key": record.key,
        "data": record.data,
    });
    let content_hash = jcs::content_hash(&hash_payload)?;

    Ok(MemoryRecord {
        id: record.record_id.clone(),
        namespace: "verified-baseline".to_owned(),
        memory_type: record.record_type.clone(),
        title,
        tags,
        visibility: Visibility::Local,
        content_hash,
        created_at: manifest.issued_at.clone(),
        updated_at: manifest.issued_at.clone(),
        context_graph_id: None,
        ual: None,
        data,
        source: MemorySource::Snapshot,
    })
}

fn snapshot_matches(
    item: &MemoryRecord,
    namespace: Option<&str>,
    memory_type: Option<&str>,
    tags: &[String],
    text: Option<&str>,
) -> bool {
    if namespace.is_some_and(|namespace| namespace != item.namespace) {
        return false;
    }
    if memory_type.is_some_and(|memory_type| memory_type != item.memory_type) {
        return false;
    }
    if !tags.iter().all(|tag| item.tags.contains(tag)) {
        return false;
    }
    if let Some(text) = text {
        let needle = text.to_lowercase();
        let haystack = format!(
            "{} {} {} {}",
            item.title, item.memory_type, item.id, item.data
        )
        .to_lowercase();
        if !haystack.contains(&needle) {
            return false;
        }
    }
    true
}

fn job_from_row(row: &[Cell]) -> Result<JobRecord, DbError> {
    let operation = match row.get(2).and_then(Cell::as_str) {
        Some("share") => JobOperation::Share,
        Some("publish") => JobOperation::Publish,
        _ => {
            return Err(DbError::Invalid(
                "stored job operation is invalid".to_owned(),
            ));
        }
    };
    let status = row
        .get(5)
        .and_then(Cell::as_str)
        .and_then(JobStatus::parse)
        .ok_or_else(|| DbError::Invalid("stored job status is invalid".to_owned()))?;

    Ok(JobRecord {
        job_id: text_at(row, 0)?,
        memory_id: text_at(row, 1)?,
        operation,
        context_graph_id: text_at(row, 3)?,
        stage: text_at(row, 4)?,
        status,
        ual: optional_text_at(row, 6),
        error_code: optional_text_at(row, 7),
        error_message: optional_text_at(row, 8),
        retryable: row
            .get(9)
            .and_then(Cell::as_i64)
            .map(|value| value != 0)
            .unwrap_or(false),
        attempts: row.get(10).and_then(Cell::as_i64).unwrap_or(0),
        updated_at: text_at(row, 11)?,
    })
}

fn job_work_from_row(row: &[Cell]) -> Result<JobWork, DbError> {
    let operation = match row.get(2).and_then(Cell::as_str) {
        Some("share") => JobOperation::Share,
        Some("publish") => JobOperation::Publish,
        _ => {
            return Err(DbError::Invalid(
                "stored job operation is invalid".to_owned(),
            ));
        }
    };
    let expected_access_policy = match optional_text_at(row, 4) {
        Some(policy) => Some(ExpectedAccessPolicy::parse(&policy).ok_or_else(|| {
            DbError::Invalid("stored expected access policy is invalid".to_owned())
        })?),
        None => None,
    };

    Ok(JobWork {
        job_id: text_at(row, 0)?,
        memory_id: text_at(row, 1)?,
        operation,
        context_graph_id: text_at(row, 3)?,
        expected_access_policy,
        publish_epochs: row.get(5).and_then(Cell::as_i64),
        payload_jsonld: text_at(row, 6)?,
        remote_stage: text_at(row, 7)?,
        ual: optional_text_at(row, 8),
        attempts: row.get(9).and_then(Cell::as_i64).unwrap_or(0),
    })
}

fn text_at(row: &[Cell], index: usize) -> Result<String, DbError> {
    row.get(index)
        .and_then(Cell::as_str)
        .map(str::to_owned)
        .ok_or_else(|| DbError::Invalid(format!("column {index} is missing or not text")))
}

fn optional_text_at(row: &[Cell], index: usize) -> Option<String> {
    row.get(index).and_then(Cell::as_str).map(str::to_owned)
}

fn is_unique_violation(error: &StoreError) -> bool {
    matches!(error, StoreError::Sqlite { code, .. } if (code & 0xff) == 19)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use rand::RngCore;
    use serde_json::json;

    use super::{
        Database, FindQuery, JobOperation, JobStatus, MemorySource, NewJob, NewMemory,
        idempotency_key,
    };
    use crate::ids;

    fn temp_database() -> Database {
        let dir = std::env::temp_dir().join(format!("membridge-db-{}", ids::ulid()));
        fs::create_dir_all(&dir).unwrap();
        let mut key = vec![0_u8; 32];
        rand::rng().fill_bytes(&mut key);
        Database::open(dir.join("test.db"), &key).unwrap()
    }

    fn memory() -> NewMemory {
        NewMemory {
            namespace: "axiom-workspace".to_owned(),
            memory_type: "finding".to_owned(),
            title: "Unrestricted tool execution detected".to_owned(),
            tags: vec!["security".to_owned(), "high".to_owned()],
            data: json!({"agent": "claude-code", "ruleId": "BB-042"}),
        }
    }

    #[test]
    fn remember_and_find_by_text_tag_and_namespace() {
        let db = temp_database();
        let first = db.remember(memory()).unwrap();
        let second = db
            .remember(NewMemory {
                namespace: "other".to_owned(),
                memory_type: "note".to_owned(),
                title: "Path handling".to_owned(),
                tags: vec!["paths".to_owned()],
                data: json!({"path": "C:\\repo\\file.rs"}),
            })
            .unwrap();

        assert_eq!(first.visibility.as_str(), "local");
        assert!(first.content_hash.starts_with("sha256:"));

        let page = db
            .find(FindQuery {
                text: Some("unrestricted tool".to_owned()),
                tags: vec!["security".to_owned()],
                ..FindQuery::default()
            })
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, first.id);
        assert_eq!(page.rules_status, "stale");

        let all = db.find(FindQuery::default()).unwrap();
        assert_eq!(all.total, 2);
        assert_eq!(all.items[1].id, first.id);
        assert_eq!(all.items[0].id, second.id);

        let none = db
            .find(FindQuery {
                namespace: Some("other".to_owned()),
                tags: vec!["security".to_owned()],
                ..FindQuery::default()
            })
            .unwrap();
        assert_eq!(none.total, 0);
    }

    #[test]
    fn content_hash_is_deterministic_and_input_order_independent() {
        let db = temp_database();
        let first = db.remember(memory()).unwrap();
        let second = db
            .remember(NewMemory {
                data: json!({"ruleId": "BB-042", "agent": "claude-code"}),
                ..memory()
            })
            .unwrap();
        assert_eq!(first.content_hash, second.content_hash);
        assert_ne!(first.id, second.id);
    }

    #[test]
    fn rejects_invalid_memory_input() {
        let db = temp_database();
        let mut invalid = memory();
        invalid.title = "   ".to_owned();
        assert!(db.remember(invalid).is_err());

        let mut invalid = memory();
        invalid.data = json!(["not", "an", "object"]);
        assert!(db.remember(invalid).is_err());
    }

    #[test]
    fn enqueue_is_durable_idempotent_and_blocked_without_node() {
        let db = temp_database();
        let memory = db.remember(memory()).unwrap();
        let request = NewJob {
            memory_id: memory.id.clone(),
            operation: JobOperation::Publish,
            context_graph_id: "axiom-team".to_owned(),
            expected_access_policy: None,
            publish_epochs: Some(2),
        };
        let key = idempotency_key(&request);
        let blocker = super::JobBlocker {
            code: "node_unavailable",
            message: "no DKG node is configured".to_owned(),
        };

        let first = db
            .enqueue_job(request.clone(), &key, Some(blocker.clone()))
            .unwrap();
        assert!(!first.deduplicated);
        assert_eq!(first.job.status, JobStatus::Blocked);
        assert_eq!(first.job.error_code.as_deref(), Some("node_unavailable"));
        assert_eq!(first.job.stage, "queued");

        let second = db.enqueue_job(request, &key, Some(blocker)).unwrap();
        assert!(second.deduplicated);
        assert_eq!(second.job.job_id, first.job.job_id);

        let fetched = db.get_job(&first.job.job_id).unwrap().unwrap();
        assert_eq!(fetched.operation, JobOperation::Publish);
        assert_eq!(fetched.attempts, 0);
        assert_eq!(
            db.store
                .query_i64(
                    "SELECT count(*) FROM audit_events WHERE action = 'publish'",
                    &[]
                )
                .unwrap(),
            1
        );
    }

    #[test]
    fn applies_a_verified_snapshot_and_rejects_rollback() {
        use crate::snapshot::{
            KeyRegistry, RegistryKey, SnapshotRecord, generate_keypair, load_keypair, sign_bundle,
            verify_bundle,
        };

        let db = temp_database();
        let (pkcs8, public) = generate_keypair().unwrap();
        let pair = load_keypair(pkcs8.as_slice()).unwrap();
        let registry = KeyRegistry {
            keys: vec![RegistryKey {
                key_id: "curator-test".to_owned(),
                public_key: public,
                revoked: false,
            }],
        };
        let records = vec![SnapshotRecord {
            record_id: "rule-1".to_owned(),
            record_type: "rule".to_owned(),
            key: "BB-042".to_owned(),
            data: json!({"severity": "high"}),
            operation: crate::snapshot::SnapshotOperation::Upsert,
        }];
        let bundle = sign_bundle(&pair, "curator-test", 1, records, None, None).unwrap();
        let verified = verify_bundle(&bundle, &registry, &crate::time::now_rfc3339()).unwrap();

        db.apply_snapshot(&verified).unwrap();
        let status = db.active_snapshot().unwrap().unwrap();
        assert_eq!(status.version, 1);
        assert_eq!(status.record_count, 1);
        assert_eq!(status.rules_status, "fresh");
        assert_eq!(db.find(FindQuery::default()).unwrap().rules_status, "fresh");
        assert_eq!(
            db.store
                .query_i64("SELECT count(*) FROM snapshot_records", &[])
                .unwrap(),
            1
        );

        let local = db.remember(memory()).unwrap();
        let merged = db
            .find(FindQuery {
                include_snapshots: true,
                ..FindQuery::default()
            })
            .unwrap();
        assert_eq!(merged.total, 2);
        assert_eq!(
            merged
                .items
                .iter()
                .filter(|item| item.source == MemorySource::Snapshot)
                .count(),
            1
        );
        assert!(
            merged
                .items
                .iter()
                .any(|item| item.id == local.id && item.source == MemorySource::Local)
        );
        let local_only = db
            .find(FindQuery {
                namespace: Some("axiom-workspace".to_owned()),
                include_snapshots: true,
                ..FindQuery::default()
            })
            .unwrap();
        assert_eq!(local_only.total, 1);
        assert_eq!(local_only.items[0].source, MemorySource::Local);

        let again = verify_bundle(&bundle, &registry, &crate::time::now_rfc3339()).unwrap();
        assert!(db.apply_snapshot(&again).is_err());
    }

    #[test]
    fn applies_a_delta_and_rejects_a_wrong_base() {
        use crate::snapshot::{
            KeyRegistry, RegistryKey, SnapshotKind, SnapshotOperation, SnapshotRecord,
            generate_keypair, load_keypair, sign_bundle, sign_bundle_with_options, verify_bundle,
        };

        let db = temp_database();
        let (pkcs8, public) = generate_keypair().unwrap();
        let pair = load_keypair(pkcs8.as_slice()).unwrap();
        let registry = KeyRegistry {
            keys: vec![RegistryKey {
                key_id: "curator-test".to_owned(),
                public_key: public,
                revoked: false,
            }],
        };
        let full = sign_bundle(
            &pair,
            "curator-test",
            1,
            vec![SnapshotRecord {
                record_id: "rule-1".to_owned(),
                record_type: "rule".to_owned(),
                key: "BB-042".to_owned(),
                data: json!({"severity": "high"}),
                operation: SnapshotOperation::Upsert,
            }],
            None,
            None,
        )
        .unwrap();
        let verified = verify_bundle(&full, &registry, &crate::time::now_rfc3339()).unwrap();
        db.apply_snapshot(&verified).unwrap();

        let delta = sign_bundle_with_options(
            &pair,
            "curator-test",
            2,
            SnapshotKind::Delta,
            Some(1),
            vec![
                SnapshotRecord {
                    record_id: "rule-2".to_owned(),
                    record_type: "rule".to_owned(),
                    key: "BB-007".to_owned(),
                    data: json!({"severity": "medium"}),
                    operation: SnapshotOperation::Upsert,
                },
                SnapshotRecord {
                    record_id: "rule-1".to_owned(),
                    record_type: "rule".to_owned(),
                    key: "BB-042".to_owned(),
                    data: json!({}),
                    operation: SnapshotOperation::Delete,
                },
            ],
            None,
            None,
        )
        .unwrap();
        let verified = verify_bundle(&delta, &registry, &crate::time::now_rfc3339()).unwrap();
        db.apply_snapshot(&verified).unwrap();

        let status = db.active_snapshot().unwrap().unwrap();
        assert_eq!(status.version, 2);
        assert_eq!(status.kind, SnapshotKind::Delta);
        assert_eq!(status.base_version, Some(1));
        assert_eq!(status.record_count, 1);
        let active = db.active_snapshot_bundle().unwrap().unwrap();
        assert_eq!(active.records.len(), 1);
        assert_eq!(active.records[0].record_id, "rule-2");

        let wrong_base = sign_bundle_with_options(
            &pair,
            "curator-test",
            3,
            SnapshotKind::Delta,
            Some(1),
            vec![SnapshotRecord {
                record_id: "rule-3".to_owned(),
                record_type: "rule".to_owned(),
                key: "BB-099".to_owned(),
                data: json!({}),
                operation: SnapshotOperation::Upsert,
            }],
            None,
            None,
        )
        .unwrap();
        let verified = verify_bundle(&wrong_base, &registry, &crate::time::now_rfc3339()).unwrap();
        assert!(db.apply_snapshot(&verified).is_err());
    }

    #[test]
    fn rejects_did_context_graph_and_unknown_memory() {
        let db = temp_database();
        let memory = db.remember(memory()).unwrap();

        let did = NewJob {
            memory_id: memory.id.clone(),
            operation: JobOperation::Share,
            context_graph_id: "did:dkg:context-graph:axiom".to_owned(),
            expected_access_policy: None,
            publish_epochs: None,
        };
        assert!(db.enqueue_job(did, "key-1", None).is_err());

        let missing = NewJob {
            memory_id: "mb_missing".to_owned(),
            operation: JobOperation::Share,
            context_graph_id: "axiom-team".to_owned(),
            expected_access_policy: None,
            publish_epochs: None,
        };
        assert!(db.enqueue_job(missing, "key-2", None).is_err());
    }

    #[test]
    fn prune_removes_old_audits_and_terminal_jobs_without_touching_memories() {
        let db = temp_database();
        let mem = db.remember(memory()).unwrap();

        let completed = db
            .enqueue_job(
                NewJob {
                    memory_id: mem.id.clone(),
                    operation: JobOperation::Share,
                    context_graph_id: "axiom-team".to_owned(),
                    expected_access_policy: None,
                    publish_epochs: None,
                },
                "prune-completed",
                None,
            )
            .unwrap()
            .job;
        db.complete_job(&completed.job_id, None, super::Visibility::Shared)
            .unwrap();

        let queued = db
            .enqueue_job(
                NewJob {
                    memory_id: mem.id.clone(),
                    operation: JobOperation::Publish,
                    context_graph_id: "axiom-team".to_owned(),
                    expected_access_policy: None,
                    publish_epochs: Some(2),
                },
                "prune-queued",
                None,
            )
            .unwrap()
            .job;

        // Cutoff in the future prunes existing audit_events and succeeded jobs,
        // but keeps local memories and non-terminal jobs intact.
        let report = db.prune_before("2099-01-01T00:00:00.000Z", true).unwrap();
        assert!(report.deleted_audit_events >= 1);
        assert_eq!(report.deleted_outbox_jobs, 1);
        assert!(report.vacuumed);
        assert!(db.get_memory(&mem.id).unwrap().is_some());
        assert!(db.get_job(&completed.job_id).unwrap().is_none());
        assert!(db.get_job(&queued.job_id).unwrap().is_some());
    }
}
