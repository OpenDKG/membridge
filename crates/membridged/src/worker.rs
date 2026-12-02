//! Durable outbox worker.
//!
//! One worker drains at most one job at a time. Every remote step is persisted
//! before the next call so a crash resumes from `remote_stage` instead of
//! creating a second Knowledge Asset.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use thiserror::Error;

use crate::bridge::{BridgeError, NodeBridge, PublishOutcome};
use crate::db::{Database, DbError, ExpectedAccessPolicy, JobWork, Visibility};

const RECHECK_SECS: u64 = 30;
const MAX_ATTEMPTS: i64 = 8;

/// Errors from the worker loop itself.
#[derive(Debug, Error)]
pub enum WorkerError {
    #[error(transparent)]
    Db(#[from] DbError),

    #[error("the encrypted store lock is poisoned")]
    StorePoisoned,
}

/// One-job-at-a-time outbox worker.
pub struct Worker {
    db: Arc<Mutex<Database>>,
    bridge: Arc<dyn NodeBridge>,
}

impl Worker {
    pub fn new(db: Arc<Mutex<Database>>, bridge: Arc<dyn NodeBridge>) -> Self {
        Self { db, bridge }
    }

    /// Process one job if one is ready. Returns the job ID that was touched.
    pub fn run_once(&self) -> Result<Option<String>, WorkerError> {
        let job = {
            let db = self.lock()?;
            db.claim_next_job()?
        };
        let Some(job) = job else {
            return Ok(None);
        };
        let job_id = job.job_id.clone();
        self.process(job)?;
        Ok(Some(job_id))
    }

    fn process(&self, mut job: JobWork) -> Result<(), WorkerError> {
        let readiness = self.bridge.readiness();
        if let Some(blocker) = readiness.blocker() {
            self.lock()?
                .block_job(&job.job_id, blocker.code, &blocker.message, RECHECK_SECS)?;
            return Ok(());
        }

        // Jobs queued without an explicit policy (including ones stored by
        // older builds) expect a private Context Graph.
        let expected = job
            .expected_access_policy
            .unwrap_or(ExpectedAccessPolicy::Private);
        match self.bridge.context_graph_policy(&job.context_graph_id) {
            Ok(Some(observed)) if observed == expected.as_str() => {}
            Ok(Some(observed)) => {
                self.lock()?.fail_job(
                    &job.job_id,
                    "ACCESS_POLICY_MISMATCH",
                    &format!(
                        "expected context graph policy {}, node reports {observed}",
                        expected.as_str()
                    ),
                )?;
                return Ok(());
            }
            Ok(None) => {
                self.lock()?.block_job(
                    &job.job_id,
                    "CONTEXT_GRAPH_NOT_FOUND",
                    "context graph is not visible on the node yet",
                    RECHECK_SECS,
                )?;
                return Ok(());
            }
            Err(error) => {
                self.handle_bridge_error(&job, error)?;
                return Ok(());
            }
        }

        loop {
            match job.remote_stage.as_str() {
                "queued" | "create" => {
                    let name = asset_name(&job.job_id);
                    if let Err(error) = self.bridge.create_asset(&job.context_graph_id, &name) {
                        self.handle_bridge_error(&job, error)?;
                        return Ok(());
                    }
                    job.remote_stage = "created".to_owned();
                    self.lock()?
                        .update_job_stage(&job.job_id, "created", Some(&name))?;
                }
                "created" | "write" => {
                    let quads = match quads_from_payload(&job.payload_jsonld) {
                        Ok(quads) => quads,
                        Err(message) => {
                            self.lock()?
                                .fail_job(&job.job_id, "INVALID_PAYLOAD", &message)?;
                            return Ok(());
                        }
                    };
                    let name = asset_name(&job.job_id);
                    if let Err(error) =
                        self.bridge
                            .write_quads(&job.context_graph_id, &name, &quads)
                    {
                        self.handle_bridge_error(&job, error)?;
                        return Ok(());
                    }
                    job.remote_stage = "written".to_owned();
                    self.lock()?
                        .update_job_stage(&job.job_id, "written", None)?;
                }
                "written" | "finalize" => {
                    let name = asset_name(&job.job_id);
                    if let Err(error) = self.bridge.finalize(&job.context_graph_id, &name) {
                        self.handle_bridge_error(&job, error)?;
                        return Ok(());
                    }
                    job.remote_stage = "finalized".to_owned();
                    self.lock()?
                        .update_job_stage(&job.job_id, "finalized", None)?;
                }
                "finalized" | "share" => {
                    let name = asset_name(&job.job_id);
                    if let Err(error) = self.bridge.share(&job.context_graph_id, &name) {
                        self.handle_bridge_error(&job, error)?;
                        return Ok(());
                    }
                    job.remote_stage = "shared".to_owned();
                    self.lock()?.update_job_stage(&job.job_id, "shared", None)?;
                }
                "shared" | "publish" => {
                    if job.operation == crate::db::JobOperation::Share {
                        self.lock()?
                            .complete_job(&job.job_id, None, Visibility::Shared)?;
                        return Ok(());
                    }

                    let name = asset_name(&job.job_id);
                    match self
                        .bridge
                        .publish(&job.context_graph_id, &name, job.publish_epochs)
                    {
                        Ok(outcome) => {
                            self.finish_publish(&job.job_id, outcome)?;
                            return Ok(());
                        }
                        Err(error) if error.status == 409 => {
                            // A crash after a successful mint can produce this
                            // on retry. Recover the UAL from node history
                            // instead of claiming a new publish.
                            match self.bridge.history_ual(&job.context_graph_id, &name) {
                                Ok(Some(ual)) => {
                                    self.finish_publish(
                                        &job.job_id,
                                        PublishOutcome {
                                            ual,
                                            tx_hash: None,
                                            ka_id: None,
                                        },
                                    )?;
                                    return Ok(());
                                }
                                _ if job.attempts < MAX_ATTEMPTS => {
                                    self.lock()?.block_job(
                                        &job.job_id,
                                        &error.code,
                                        &format!(
                                            "publish conflict; waiting for node history: {}",
                                            error.message
                                        ),
                                        15,
                                    )?;
                                    return Ok(());
                                }
                                _ => {
                                    self.lock()?.fail_job(
                                        &job.job_id,
                                        "RETRY_EXHAUSTED",
                                        &format!(
                                            "{} after {} attempts: {}",
                                            error.code, job.attempts, error.message
                                        ),
                                    )?;
                                    return Ok(());
                                }
                            }
                        }
                        Err(error) => {
                            self.handle_bridge_error(&job, error)?;
                            return Ok(());
                        }
                    }
                }
                "completed" | "succeeded" => return Ok(()),
                other => {
                    self.lock()?.fail_job(
                        &job.job_id,
                        "INVALID_STAGE",
                        &format!("unknown outbox stage {other}"),
                    )?;
                    return Ok(());
                }
            }
        }
    }

    fn finish_publish(&self, job_id: &str, outcome: PublishOutcome) -> Result<(), WorkerError> {
        if outcome.ual.trim().is_empty() {
            self.lock()?.fail_job(
                job_id,
                "PUBLISH_NO_UAL",
                "publish response did not contain a UAL",
            )?;
            return Ok(());
        }
        self.lock()?
            .complete_job(job_id, Some(&outcome.ual), Visibility::Published)?;
        Ok(())
    }

    fn handle_bridge_error(&self, job: &JobWork, error: BridgeError) -> Result<(), WorkerError> {
        let db = self.lock()?;
        if error.retryable && job.attempts < MAX_ATTEMPTS {
            db.block_job(
                &job.job_id,
                &error.code,
                &error.message,
                retry_delay(job.attempts),
            )?;
        } else if error.retryable {
            db.fail_job(
                &job.job_id,
                "RETRY_EXHAUSTED",
                &format!(
                    "{} after {} attempts: {}",
                    error.code, job.attempts, error.message
                ),
            )?;
        } else {
            db.fail_job(&job.job_id, &error.code, &error.message)?;
        }
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Database>, WorkerError> {
        self.db.lock().map_err(|_| WorkerError::StorePoisoned)
    }
}

/// Start the background worker loop.
pub fn spawn(
    db: Arc<Mutex<Database>>,
    bridge: Arc<dyn NodeBridge>,
    interval: Duration,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let worker = Worker::new(db, bridge);
        loop {
            if let Err(error) = worker.run_once() {
                eprintln!("membridge worker: {error}");
            }
            thread::sleep(interval);
        }
    })
}

/// Deterministic node asset name for a job. A retried create reuses it.
pub fn asset_name(job_id: &str) -> String {
    let suffix = job_id.strip_prefix("job_").unwrap_or(job_id).to_lowercase();
    format!("membridge-{suffix}")
}

fn retry_delay(attempts: i64) -> u64 {
    let exponent = attempts.clamp(1, 7) as u32;
    (5_u64 * 2_u64.pow(exponent - 1)).min(300)
}

fn quads_from_payload(payload_jsonld: &str) -> Result<Vec<Value>, String> {
    let payload: Value = serde_json::from_str(payload_jsonld).map_err(|error| error.to_string())?;
    let subject = payload
        .get("@id")
        .and_then(Value::as_str)
        .ok_or_else(|| "frozen payload is missing @id".to_owned())?;
    let mut quads = Vec::new();

    if let Some(title) = payload.get("schema:name").and_then(Value::as_str) {
        push_quad(&mut quads, subject, "https://schema.org/name", title);
    }
    if let Some(namespace) = payload.get("mb:namespace").and_then(Value::as_str) {
        push_quad(
            &mut quads,
            subject,
            "https://membridge.dev/ns/v1#namespace",
            namespace,
        );
    }
    if let Some(memory_type) = payload.get("mb:memoryType").and_then(Value::as_str) {
        push_quad(
            &mut quads,
            subject,
            "https://membridge.dev/ns/v1#memoryType",
            memory_type,
        );
    }
    if let Some(content_hash) = payload.get("mb:contentHash").and_then(Value::as_str) {
        push_quad(
            &mut quads,
            subject,
            "https://membridge.dev/ns/v1#contentHash",
            content_hash,
        );
    }
    if let Some(tags) = payload.get("mb:tags").and_then(Value::as_array) {
        for tag in tags.iter().filter_map(Value::as_str) {
            push_quad(&mut quads, subject, "https://membridge.dev/ns/v1#tag", tag);
        }
    }
    if let Some(data) = payload.get("mb:data") {
        push_quad(
            &mut quads,
            subject,
            "https://membridge.dev/ns/v1#data",
            &serde_json::to_string(data).map_err(|error| error.to_string())?,
        );
    }

    if quads.is_empty() {
        return Err("frozen payload produced no quads".to_owned());
    }
    Ok(quads)
}

fn push_quad(quads: &mut Vec<Value>, subject: &str, predicate: &str, object: &str) {
    quads.push(json!({
        "subject": subject,
        "predicate": predicate,
        "object": literal(object),
    }));
}

fn literal(value: &str) -> String {
    let mut output = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            ch if (ch as u32) < 0x20 => output.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => output.push(ch),
        }
    }
    output.push('"');
    output
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rand::RngCore;
    use serde_json::Value;

    use super::{Worker, asset_name, retry_delay};
    use crate::bridge::{BridgeError, NodeBridge, PublishOutcome};
    use crate::db::{
        Database, ExpectedAccessPolicy, FindQuery, JobOperation, NewJob, NewMemory, Visibility,
        idempotency_key,
    };
    use crate::node::Readiness;
    use crate::{ids, time};

    struct FakeState {
        readiness: Readiness,
        policy: Option<String>,
        fail_write_once: bool,
        publish_conflict: bool,
        history_ual: Option<String>,
        calls: Vec<String>,
    }

    struct FakeBridge {
        state: Mutex<FakeState>,
    }

    impl FakeBridge {
        fn new() -> Self {
            Self {
                state: Mutex::new(FakeState {
                    readiness: Readiness::Ready,
                    policy: Some("private".to_owned()),
                    fail_write_once: false,
                    publish_conflict: false,
                    history_ual: Some("did:dkg:base:84532/0xabc/7".to_owned()),
                    calls: Vec::new(),
                }),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.state.lock().unwrap().calls.clone()
        }
    }

    impl NodeBridge for FakeBridge {
        fn readiness(&self) -> Readiness {
            self.state.lock().unwrap().readiness.clone()
        }

        fn context_graph_policy(&self, _: &str) -> Result<Option<String>, BridgeError> {
            Ok(self.state.lock().unwrap().policy.clone())
        }

        fn create_asset(&self, _: &str, name: &str) -> Result<(), BridgeError> {
            self.state
                .lock()
                .unwrap()
                .calls
                .push(format!("create:{name}"));
            Ok(())
        }

        fn write_quads(&self, _: &str, _: &str, quads: &[Value]) -> Result<(), BridgeError> {
            let mut state = self.state.lock().unwrap();
            state.calls.push(format!("write:{}", quads.len()));
            if state.fail_write_once {
                state.fail_write_once = false;
                return Err(BridgeError {
                    status: 503,
                    code: "NODE_TRANSPORT".to_owned(),
                    message: "injected write failure".to_owned(),
                    retryable: true,
                });
            }
            Ok(())
        }

        fn finalize(&self, _: &str, _: &str) -> Result<(), BridgeError> {
            self.state.lock().unwrap().calls.push("finalize".to_owned());
            Ok(())
        }

        fn share(&self, _: &str, _: &str) -> Result<(), BridgeError> {
            self.state.lock().unwrap().calls.push("share".to_owned());
            Ok(())
        }

        fn publish(&self, _: &str, _: &str, _: Option<i64>) -> Result<PublishOutcome, BridgeError> {
            let mut state = self.state.lock().unwrap();
            state.calls.push("publish".to_owned());
            if state.publish_conflict {
                return Err(BridgeError {
                    status: 409,
                    code: "PUBLISH_NOT_FULL_SHARE".to_owned(),
                    message: "already published".to_owned(),
                    retryable: false,
                });
            }
            Ok(PublishOutcome {
                ual: "did:dkg:base:84532/0xabc/7".to_owned(),
                tx_hash: Some("0xdeadbeef".to_owned()),
                ka_id: Some("7".to_owned()),
            })
        }

        fn history_ual(&self, _: &str, _: &str) -> Result<Option<String>, BridgeError> {
            Ok(self.state.lock().unwrap().history_ual.clone())
        }
    }

    fn setup(operation: JobOperation) -> std::sync::Arc<Mutex<Database>> {
        setup_with_policy(operation, Some(ExpectedAccessPolicy::Private))
    }

    fn setup_with_policy(
        operation: JobOperation,
        expected_access_policy: Option<ExpectedAccessPolicy>,
    ) -> std::sync::Arc<Mutex<Database>> {
        let dir = std::env::temp_dir().join(format!("membridge-worker-{}", ids::ulid()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut key = vec![0_u8; 32];
        rand::rng().fill_bytes(&mut key);
        let db = Database::open(dir.join("test.db"), &key).unwrap();
        let memory = db
            .remember(NewMemory {
                namespace: "worker-test".to_owned(),
                memory_type: "finding".to_owned(),
                title: "Worker test".to_owned(),
                tags: vec!["security".to_owned()],
                data: serde_json::json!({"ok": true}),
            })
            .unwrap();
        let job = NewJob {
            memory_id: memory.id,
            operation,
            context_graph_id: "axiom-team".to_owned(),
            expected_access_policy,
            publish_epochs: (operation == JobOperation::Publish).then_some(2),
        };
        let key = idempotency_key(&job);
        db.enqueue_job(job, &key, None).unwrap();
        std::sync::Arc::new(Mutex::new(db))
    }

    fn run(worker: &Worker) -> String {
        worker.run_once().unwrap().expect("a job was expected")
    }

    #[test]
    fn publish_resumes_from_the_failed_step_without_recreating_the_asset() {
        let db = setup(JobOperation::Publish);
        let bridge = std::sync::Arc::new(FakeBridge::new());
        {
            bridge.state.lock().unwrap().fail_write_once = true;
        }
        let worker = Worker::new(std::sync::Arc::clone(&db), bridge.clone());

        let job_id = run(&worker);
        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Blocked);
        assert_eq!(job.stage, "created");
        let calls = bridge.calls();
        assert!(calls[0].starts_with("create:membridge-"));
        assert!(calls[1].starts_with("write:"));

        // Clear the backoff for a deterministic test, then resume.
        db.lock()
            .unwrap()
            .block_job(&job_id, "TEST_RETRY", "retry now", 0)
            .unwrap();
        run(&worker);

        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Succeeded);
        assert_eq!(job.stage, "completed");
        assert_eq!(job.ual.as_deref(), Some("did:dkg:base:84532/0xabc/7"));
        let calls = bridge.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.starts_with("create:"))
                .count(),
            1
        );
        assert_eq!(calls.iter().filter(|call| call == &"finalize").count(), 1);
        assert_eq!(calls.iter().filter(|call| call == &"publish").count(), 1);

        let memories = db.lock().unwrap().find(FindQuery::default()).unwrap();
        assert_eq!(memories.items[0].visibility, Visibility::Published);
        assert_eq!(
            memories.items[0].ual.as_deref(),
            Some("did:dkg:base:84532/0xabc/7")
        );
    }

    #[test]
    fn share_job_completes_as_shared_without_a_ual() {
        let db = setup(JobOperation::Share);
        let bridge = std::sync::Arc::new(FakeBridge::new());
        let worker = Worker::new(std::sync::Arc::clone(&db), bridge);

        let job_id = run(&worker);
        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Succeeded);
        assert_eq!(job.ual, None);
        let memories = db.lock().unwrap().find(FindQuery::default()).unwrap();
        assert_eq!(memories.items[0].visibility, Visibility::Shared);
    }

    #[test]
    fn funding_blocker_keeps_the_job_durable() {
        let db = setup(JobOperation::Publish);
        let bridge = std::sync::Arc::new(FakeBridge::new());
        bridge.state.lock().unwrap().readiness = Readiness::FundingRequired {
            message: "zero balance".to_owned(),
        };
        let worker = Worker::new(std::sync::Arc::clone(&db), bridge.clone());

        let job_id = run(&worker);
        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Blocked);
        assert_eq!(job.error_code.as_deref(), Some("funding_required"));
        assert!(bridge.calls().is_empty());
    }

    #[test]
    fn policy_mismatch_fails_before_any_remote_step() {
        let db = setup(JobOperation::Publish);
        let bridge = std::sync::Arc::new(FakeBridge::new());
        bridge.state.lock().unwrap().policy = Some("public".to_owned());
        let worker = Worker::new(std::sync::Arc::clone(&db), bridge.clone());

        let job_id = run(&worker);
        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Failed);
        assert_eq!(job.error_code.as_deref(), Some("ACCESS_POLICY_MISMATCH"));
        assert!(bridge.calls().is_empty());
    }

    #[test]
    fn job_without_policy_expects_private_and_fails_on_a_public_graph() {
        for operation in [JobOperation::Share, JobOperation::Publish] {
            let db = setup_with_policy(operation, None);
            let bridge = std::sync::Arc::new(FakeBridge::new());
            bridge.state.lock().unwrap().policy = Some("public".to_owned());
            let worker = Worker::new(std::sync::Arc::clone(&db), bridge.clone());

            let job_id = run(&worker);
            let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
            assert_eq!(job.status, crate::db::JobStatus::Failed);
            assert_eq!(job.error_code.as_deref(), Some("ACCESS_POLICY_MISMATCH"));
            assert!(bridge.calls().is_empty());
        }
    }

    #[test]
    fn job_without_policy_proceeds_on_a_private_graph() {
        let db = setup_with_policy(JobOperation::Share, None);
        let bridge = std::sync::Arc::new(FakeBridge::new());
        let worker = Worker::new(std::sync::Arc::clone(&db), bridge);

        let job_id = run(&worker);
        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Succeeded);
    }

    #[test]
    fn conflict_on_retry_recovers_the_published_ual_from_history() {
        let db = setup(JobOperation::Publish);
        let bridge = std::sync::Arc::new(FakeBridge::new());
        bridge.state.lock().unwrap().publish_conflict = true;
        bridge.state.lock().unwrap().history_ual = None;
        let worker = Worker::new(std::sync::Arc::clone(&db), bridge.clone());

        let job_id = run(&worker);
        let blocked = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(blocked.status, crate::db::JobStatus::Blocked);
        assert_eq!(
            blocked.error_code.as_deref(),
            Some("PUBLISH_NOT_FULL_SHARE")
        );

        bridge.state.lock().unwrap().history_ual = Some("did:dkg:base:84532/0xabc/7".to_owned());
        db.lock()
            .unwrap()
            .block_job(&job_id, "TEST_RETRY", "retry now", 0)
            .unwrap();
        run(&worker);
        let job = db.lock().unwrap().get_job(&job_id).unwrap().unwrap();
        assert_eq!(job.status, crate::db::JobStatus::Succeeded);
        assert_eq!(job.ual.as_deref(), Some("did:dkg:base:84532/0xabc/7"));
    }

    #[test]
    fn asset_names_are_stable_and_retry_delays_are_bounded() {
        assert_eq!(asset_name("job_01JABC"), "membridge-01jabc");
        assert_eq!(asset_name("job_01JABC"), asset_name("job_01JABC"));
        assert_eq!(retry_delay(1), 5);
        assert_eq!(retry_delay(3), 20);
        assert_eq!(retry_delay(99), 300);
        assert!(time::rfc3339_after_secs(1) > time::rfc3339_from_unix_ms(0));
    }
}
