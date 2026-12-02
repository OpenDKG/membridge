//! Hardened loopback HTTP daemon.
//!
//! Every request needs an exact `Host` header and a per-session bearer token.
//! Any request carrying an `Origin` header (including `null` and `file://`) is
//! rejected: legitimate clients are local processes, not browser contexts. The
//! server is intentionally small: five contract routes plus a health route,
//! JSON only, no CORS.

use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::db::{
    Database, DbError, ExpectedAccessPolicy, FindQuery, NewJob, NewMemory, Visibility,
    idempotency_key,
};
use crate::node::{self, NodeConfig};
use crate::time::now_rfc3339;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_HEADERS: usize = 100;
const MAX_CONNECTIONS: usize = 64;
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// Runtime state shared by connection handlers.
pub struct State {
    db: Arc<Mutex<Database>>,
    token: Zeroizing<String>,
    port: u16,
    node: NodeConfig,
    worker_enabled: bool,
    started_at: String,
}

impl State {
    pub fn new(
        db: Arc<Mutex<Database>>,
        token: Zeroizing<String>,
        port: u16,
        node: NodeConfig,
        worker_enabled: bool,
    ) -> Self {
        Self {
            db,
            token,
            port,
            node,
            worker_enabled,
            started_at: now_rfc3339(),
        }
    }
}

/// Accept loop. Each connection runs in its own thread with a hard cap.
pub fn serve(listener: TcpListener, state: Arc<State>) -> io::Result<()> {
    let active = Arc::new(AtomicUsize::new(0));

    for incoming in listener.incoming() {
        let stream = match incoming {
            Ok(stream) => stream,
            Err(error) => {
                // A transient accept failure (EMFILE, ECONNABORTED, ...) must
                // not take the listener down.
                if let Some(delay) = accept_backoff(&error) {
                    eprintln!("membridged: accept failed: {error}; retrying");
                    std::thread::sleep(delay);
                }
                continue;
            }
        };

        if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
            active.fetch_sub(1, Ordering::AcqRel);
            let _ = write_response(
                &mut &stream,
                &HttpResponse::error(503, "busy", "too many concurrent connections"),
            );
            continue;
        }

        let state = Arc::clone(&state);
        let active = Arc::clone(&active);
        std::thread::spawn(move || {
            let mut stream = stream;
            let _ = handle_connection(&mut stream, &state);
            active.fetch_sub(1, Ordering::AcqRel);
        });
    }

    Ok(())
}

/// How long to pause after a failed `accept()`. Interrupted calls retry at once.
fn accept_backoff(error: &io::Error) -> Option<Duration> {
    if error.kind() == io::ErrorKind::Interrupted {
        None
    } else {
        Some(ACCEPT_BACKOFF)
    }
}

fn handle_connection(stream: &mut TcpStream, state: &State) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let outcome = read_request(stream).and_then(|request| {
        validate_request(&request, state)
            .and_then(|()| route(state, &request))
            .inspect_err(|error| {
                if error.code == "AUTH_INVALID" {
                    let _ = state.db.lock().ok().map(|db| {
                        let _ = db.record_audit(
                            "daemon",
                            "auth_fail",
                            None,
                            json!({"reason": error.code, "path": request.path}),
                        );
                    });
                }
            })
    });

    let response = outcome
        .unwrap_or_else(|error| HttpResponse::error(error.status, error.code, &error.message));
    write_response(stream, &response)
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

struct HttpError {
    status: u16,
    code: &'static str,
    message: String,
}

impl HttpError {
    fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(400, code, message)
    }
}

fn read_request(stream: &mut TcpStream) -> Result<Request, HttpError> {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0_u8; 4096];
    let header_end;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(HttpError::bad_request(
                    "EMPTY_REQUEST",
                    "connection closed before a request was received",
                ));
            }
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(position) = find_headers_end(&buffer) {
                    if position > MAX_HEADER_BYTES {
                        return Err(HttpError::new(
                            431,
                            "HEADERS_TOO_LARGE",
                            "request headers exceed the size limit",
                        ));
                    }
                    header_end = position;
                    break;
                }
                if buffer.len() > MAX_HEADER_BYTES {
                    return Err(HttpError::new(
                        431,
                        "HEADERS_TOO_LARGE",
                        "request headers exceed the size limit",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                return Err(HttpError::bad_request(
                    "READ_FAILED",
                    "request could not be read",
                ));
            }
        }
    }

    let header_text = std::str::from_utf8(&buffer[..header_end])
        .map_err(|_| HttpError::bad_request("INVALID_HEADERS", "headers are not valid UTF-8"))?;
    let mut lines = header_text.split("\r\n");

    let request_line = lines
        .next()
        .ok_or_else(|| HttpError::bad_request("INVALID_REQUEST", "missing request line"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let raw_path = parts.next().unwrap_or_default();
    let version = parts.next().unwrap_or_default();
    if method.is_empty()
        || raw_path.is_empty()
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
        || parts.next().is_some()
    {
        return Err(HttpError::bad_request(
            "INVALID_REQUEST",
            "request line must be METHOD PATH HTTP/1.1",
        ));
    }
    if !raw_path.starts_with('/') {
        return Err(HttpError::bad_request(
            "INVALID_PATH",
            "request path must start with '/'",
        ));
    }
    let path = raw_path.split('?').next().unwrap_or(raw_path).to_owned();

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(HttpError::new(
                431,
                "TOO_MANY_HEADERS",
                "too many request headers",
            ));
        }
        let (name, value) = line.split_once(':').ok_or_else(|| {
            HttpError::bad_request("INVALID_HEADERS", "header line is missing a colon")
        })?;
        let name = name.trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(HttpError::bad_request(
                "INVALID_HEADERS",
                "header name contains invalid characters",
            ));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }

    let method = method.to_ascii_uppercase();
    let content_length = match single_header(&headers, "content-length")? {
        Some(value) => Some(value.parse::<usize>().map_err(|_| {
            HttpError::bad_request("INVALID_CONTENT_LENGTH", "Content-Length is not a number")
        })?),
        None => None,
    };
    if single_header(&headers, "transfer-encoding")?.is_some() {
        return Err(HttpError::new(
            501,
            "CHUNKED_UNSUPPORTED",
            "chunked request bodies are not supported",
        ));
    }

    let body_length = content_length.unwrap_or(0);
    if body_length > MAX_BODY_BYTES {
        return Err(HttpError::new(
            413,
            "BODY_TOO_LARGE",
            "request body exceeds the 1 MiB limit",
        ));
    }
    if method == "POST" && content_length.is_none() {
        return Err(HttpError::new(
            411,
            "LENGTH_REQUIRED",
            "POST requests must send Content-Length",
        ));
    }
    if method != "POST" && body_length != 0 {
        return Err(HttpError::bad_request(
            "UNEXPECTED_BODY",
            "this method does not accept a request body",
        ));
    }

    let body_start = header_end + 4;
    let mut body = buffer[body_start..].to_vec();
    if body.len() > body_length {
        body.truncate(body_length);
    }
    while body.len() < body_length {
        let remaining = body_length - body.len();
        let mut rest = vec![0_u8; remaining];
        stream
            .read_exact(&mut rest)
            .map_err(|_| HttpError::bad_request("BODY_TRUNCATED", "request body ended early"))?;
        body.extend_from_slice(&rest);
    }

    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

fn single_header<'a>(
    headers: &'a [(String, String)],
    name: &str,
) -> Result<Option<&'a str>, HttpError> {
    let mut found = None;
    for (header, value) in headers {
        if header.as_str() == name {
            if found.is_some() {
                return Err(HttpError::bad_request(
                    "DUPLICATE_HEADER",
                    format!("{name} must appear at most once"),
                ));
            }
            found = Some(value.as_str());
        }
    }
    Ok(found)
}

fn validate_request(request: &Request, state: &State) -> Result<(), HttpError> {
    let host = single_header(&request.headers, "host")?.ok_or_else(|| {
        HttpError::bad_request("HOST_REQUIRED", "an exact Host header is required")
    })?;
    let expected_ip = format!("127.0.0.1:{}", state.port);
    let expected_name = format!("localhost:{}", state.port);
    if !(host.eq_ignore_ascii_case(&expected_ip) || host.eq_ignore_ascii_case(&expected_name)) {
        return Err(HttpError::new(
            403,
            "HOST_FORBIDDEN",
            "Host header does not match the loopback listener",
        ));
    }

    if single_header(&request.headers, "origin")?.is_some() {
        return Err(HttpError::new(
            403,
            "ORIGIN_FORBIDDEN",
            "requests carrying an Origin header are not allowed",
        ));
    }

    let authorization = single_header(&request.headers, "authorization")?
        .ok_or_else(|| HttpError::new(401, "AUTH_REQUIRED", "a bearer token is required"))?;
    let Some((scheme, token)) = authorization.split_once(' ') else {
        return Err(HttpError::new(
            401,
            "AUTH_INVALID",
            "Authorization must be a bearer token",
        ));
    };
    if !scheme.eq_ignore_ascii_case("bearer")
        || !constant_time_eq(token.as_bytes(), state.token.as_bytes())
    {
        return Err(HttpError::new(
            401,
            "AUTH_INVALID",
            "bearer token is invalid",
        ));
    }

    Ok(())
}

fn route(state: &State, request: &Request) -> Result<HttpResponse, HttpError> {
    if request.path == "/v1/health" && request.method == "GET" {
        let db = lock_db(state)?;
        let snapshot = db.active_snapshot().map_err(map_db_error)?;
        drop(db);
        let snapshots = match snapshot {
            Some(snapshot) => json!({
                "activeVersion": snapshot.version,
                "kind": snapshot.kind.as_str(),
                "expiresAt": snapshot.expires_at,
                "rulesStatus": snapshot.rules_status,
            }),
            None => json!({"rulesStatus": "stale"}),
        };
        return Ok(HttpResponse::json(
            200,
            &json!({
                "status": "ok",
                "version": crate::VERSION,
                "startedAt": state.started_at,
                "nodeConfigured": state.node.url.is_some(),
                "workerEnabled": state.worker_enabled,
                "snapshots": snapshots,
            }),
        ));
    }

    if request.path == "/v1/remember" && request.method == "POST" {
        return remember(state, request);
    }
    if request.path == "/v1/find" && request.method == "POST" {
        return find(state, request);
    }
    if request.path == "/v1/share" && request.method == "POST" {
        return enqueue(state, request, false);
    }
    if request.path == "/v1/publish" && request.method == "POST" {
        return enqueue(state, request, true);
    }
    if let Some(job_id) = request.path.strip_prefix("/v1/jobs/")
        && request.method == "GET"
    {
        return get_job(state, job_id);
    }
    if request.path == "/v1/snapshots/active" && request.method == "GET" {
        let db = lock_db(state)?;
        let snapshot = db.active_snapshot_bundle().map_err(map_db_error)?;
        drop(db);
        return snapshot
            .map(|snapshot| HttpResponse::json(200, &snapshot))
            .ok_or_else(|| {
                HttpError::new(404, "SNAPSHOT_NOT_FOUND", "no active snapshot is applied")
            });
    }

    Err(HttpError::new(
        404,
        "NOT_FOUND",
        "no route matches this request",
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RememberBody {
    namespace: String,
    #[serde(rename = "type")]
    memory_type: String,
    title: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    visibility: Option<Visibility>,
    data: Value,
}

fn remember(state: &State, request: &Request) -> Result<HttpResponse, HttpError> {
    let body: RememberBody = parse_json(&request.body)?;
    if let Some(visibility) = body.visibility
        && visibility != Visibility::Local
    {
        return Err(HttpError::bad_request(
            "INVALID_VISIBILITY",
            "remember accepts only visibility=local; share/publish change the tier",
        ));
    }

    let db = lock_db(state)?;
    let record = db
        .remember(NewMemory {
            namespace: body.namespace,
            memory_type: body.memory_type,
            title: body.title,
            tags: body.tags,
            data: body.data,
        })
        .map_err(map_db_error)?;
    drop(db);

    Ok(HttpResponse::json(
        201,
        &json!({
            "id": record.id,
            "visibility": record.visibility,
            "contentHash": record.content_hash,
            "createdAt": record.created_at,
        }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindBody {
    #[serde(default)]
    namespace: Option<String>,
    #[serde(rename = "type", default)]
    memory_type: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    include_snapshots: Option<bool>,
    #[serde(default)]
    limit: Option<usize>,
}

fn find(state: &State, request: &Request) -> Result<HttpResponse, HttpError> {
    let body: FindBody = parse_json(&request.body)?;
    let db = lock_db(state)?;
    let page = db
        .find(FindQuery {
            namespace: body.namespace,
            memory_type: body.memory_type,
            tags: body.tags,
            text: body.text,
            include_snapshots: body.include_snapshots.unwrap_or(false),
            limit: body.limit,
        })
        .map_err(map_db_error)?;
    drop(db);

    Ok(HttpResponse::json(200, &page))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareBody {
    memory_id: String,
    context_graph_id: String,
    #[serde(default)]
    expected_access_policy: Option<ExpectedAccessPolicy>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishBody {
    memory_id: String,
    context_graph_id: String,
    #[serde(default)]
    expected_access_policy: Option<ExpectedAccessPolicy>,
    #[serde(default)]
    options: Option<PublishOptions>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishOptions {
    #[serde(default)]
    publish_epochs: Option<i64>,
}

fn enqueue(state: &State, request: &Request, publish: bool) -> Result<HttpResponse, HttpError> {
    let new_job = if publish {
        let body: PublishBody = parse_json(&request.body)?;
        NewJob {
            memory_id: body.memory_id,
            operation: crate::db::JobOperation::Publish,
            context_graph_id: body.context_graph_id,
            expected_access_policy: Some(default_policy(body.expected_access_policy)),
            publish_epochs: body.options.and_then(|options| options.publish_epochs),
        }
    } else {
        let body: ShareBody = parse_json(&request.body)?;
        NewJob {
            memory_id: body.memory_id,
            operation: crate::db::JobOperation::Share,
            context_graph_id: body.context_graph_id,
            expected_access_policy: Some(default_policy(body.expected_access_policy)),
            publish_epochs: None,
        }
    };

    let key = idempotency_key(&new_job);
    {
        let db = lock_db(state)?;
        if let Some(existing) = db.find_job_by_idempotency(&key).map_err(map_db_error)? {
            drop(db);
            return Ok(HttpResponse::json(202, &existing.accepted(true)));
        }
    }

    let readiness = node::check(&state.node);
    let blocker = readiness.blocker();

    if blocker.is_none()
        && let Some(expected) = new_job.expected_access_policy
    {
        match crate::bridge::context_graph_policy(&state.node, &new_job.context_graph_id) {
            Ok(Some(observed)) if observed == expected.as_str() => {}
            Ok(Some(observed)) => {
                return Err(HttpError::new(
                    409,
                    "ACCESS_POLICY_MISMATCH",
                    format!(
                        "expected context graph policy {}, node reports {observed}",
                        expected.as_str()
                    ),
                ));
            }
            Ok(None) => {
                return Err(HttpError::new(
                    404,
                    "CONTEXT_GRAPH_NOT_FOUND",
                    "context graph is not visible on the node",
                ));
            }
            Err(error) => {
                return Err(HttpError::new(502, "NODE_PREFLIGHT_FAILED", error.message));
            }
        }
    }

    let db = lock_db(state)?;
    let outcome = db
        .enqueue_job(new_job, &key, blocker)
        .map_err(map_db_error)?;
    drop(db);

    Ok(HttpResponse::json(
        202,
        &outcome.job.accepted(outcome.deduplicated),
    ))
}

/// Share/publish always run the access-policy pre-flight. A caller that does
/// not state a policy expects `private`, so a wrong graph ID cannot push memory
/// into an open graph.
fn default_policy(requested: Option<ExpectedAccessPolicy>) -> ExpectedAccessPolicy {
    requested.unwrap_or(ExpectedAccessPolicy::Private)
}

fn get_job(state: &State, job_id: &str) -> Result<HttpResponse, HttpError> {
    if job_id.is_empty() || job_id.len() > 128 {
        return Err(HttpError::bad_request(
            "INVALID_JOB_ID",
            "job id is invalid",
        ));
    }
    let db = lock_db(state)?;
    let job = db.get_job(job_id).map_err(map_db_error)?;
    drop(db);

    job.map(|job| HttpResponse::json(200, &job))
        .ok_or_else(|| HttpError::new(404, "JOB_NOT_FOUND", "no job exists with this id"))
}

fn lock_db(state: &State) -> Result<std::sync::MutexGuard<'_, Database>, HttpError> {
    state.db.lock().map_err(|_| {
        HttpError::new(
            500,
            "STORE_POISONED",
            "the encrypted store is unavailable after an internal error",
        )
    })
}

fn map_db_error(error: DbError) -> HttpError {
    match error {
        DbError::Invalid(message) => HttpError::bad_request("INVALID_INPUT", message),
        DbError::MemoryNotFound(id) => HttpError::new(
            404,
            "MEMORY_NOT_FOUND",
            format!("memory {id} was not found"),
        ),
        DbError::JobNotFound(id) => {
            HttpError::new(404, "JOB_NOT_FOUND", format!("job {id} was not found"))
        }
        _ => HttpError::new(
            500,
            "STORE_ERROR",
            "the encrypted store could not complete the request",
        ),
    }
}

fn parse_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, HttpError> {
    if body.is_empty() {
        return Err(HttpError::bad_request(
            "EMPTY_BODY",
            "a JSON request body is required",
        ));
    }
    serde_json::from_slice(body)
        .map_err(|_| HttpError::bad_request("INVALID_JSON", "request body is not valid JSON"))
}

struct HttpResponse {
    status: u16,
    body: String,
    extra_headers: Vec<(&'static str, String)>,
}

impl HttpResponse {
    fn json(status: u16, value: &impl serde::Serialize) -> Self {
        Self {
            status,
            body: serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned()),
            extra_headers: Vec::new(),
        }
    }

    fn error(status: u16, code: &'static str, message: &str) -> Self {
        let mut response = Self::json(
            status,
            &json!({"error": {"code": code, "message": message}}),
        );
        if status == 401 {
            response
                .extra_headers
                .push(("WWW-Authenticate", "Bearer".to_owned()));
        }
        response
    }
}

fn write_response(stream: &mut impl Write, response: &HttpResponse) -> io::Result<()> {
    let mut output = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        response.status,
        reason_phrase(response.status),
        response.body.len()
    );
    for (name, value) in &response.extra_headers {
        output.push_str(name);
        output.push_str(": ");
        output.push_str(value);
        output.push_str("\r\n");
    }
    output.push_str("\r\n");
    output.push_str(&response.body);

    stream.write_all(output.as_bytes())?;
    stream.flush()
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}

fn find_headers_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    let length = left.len().min(right.len());
    for index in 0..length {
        difference |= usize::from(left[index] ^ right[index]);
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::{accept_backoff, constant_time_eq, default_policy, find_headers_end};
    use crate::db::ExpectedAccessPolicy;

    #[test]
    fn accept_errors_back_off_instead_of_stopping() {
        let interrupted = io::Error::from(io::ErrorKind::Interrupted);
        assert_eq!(accept_backoff(&interrupted), None);
        for kind in [
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::OutOfMemory,
            io::ErrorKind::Other,
        ] {
            let error = io::Error::from(kind);
            assert_eq!(accept_backoff(&error), Some(super::ACCEPT_BACKOFF));
        }
    }

    #[test]
    fn missing_access_policy_defaults_to_private() {
        assert_eq!(default_policy(None), ExpectedAccessPolicy::Private);
        assert_eq!(
            default_policy(Some(ExpectedAccessPolicy::Public)),
            ExpectedAccessPolicy::Public
        );
    }

    #[test]
    fn constant_time_comparison_matches_bytes() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[test]
    fn finds_header_boundary() {
        assert_eq!(find_headers_end(b"a\r\n\r\nb"), Some(1));
        assert_eq!(find_headers_end(b"abc"), None);
    }
}
