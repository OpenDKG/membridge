//! Real loopback HTTP tests for the daemon boundary.
//!
//! These tests bind an ephemeral port, start the production server, and speak
//! raw HTTP so Host/Origin/token behavior is tested before any client library
//! normalizes it away.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use membridge::daemon::{self, State};
use membridge::db::Database;
use membridge::node::NodeConfig;
use rand::RngCore;
use serde_json::Value;
use zeroize::Zeroizing;

struct TestDaemon {
    port: u16,
    token: String,
    data_dir: PathBuf,
    startup: Duration,
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "membridge-http-{}-{}",
        std::process::id(),
        membridge::ids::ulid()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn start_daemon() -> TestDaemon {
    let started = Instant::now();
    let data_dir = temp_dir();
    let mut key = vec![0_u8; 32];
    rand::rng().fill_bytes(&mut key);
    let database = Database::open(data_dir.join("test.db"), &key).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let token = "a".repeat(64);
    let state = Arc::new(State::new(
        Arc::new(Mutex::new(database)),
        Zeroizing::new(token.clone()),
        port,
        NodeConfig::default(),
        false,
    ));
    thread::spawn(move || {
        let _ = daemon::serve(listener, state);
    });

    let mut daemon = TestDaemon {
        port,
        token,
        data_dir,
        startup: Duration::ZERO,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let response = daemon.request(
            "GET /v1/health HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n",
        );
        if response.starts_with("HTTP/1.1 200 ") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not become ready: {response}"
        );
        thread::sleep(Duration::from_millis(20));
    }

    daemon.startup = started.elapsed();
    daemon
}

impl TestDaemon {
    fn request(&self, template: &str) -> String {
        let host = format!("127.0.0.1:{}", self.port);
        let request = template
            .replace("{host}", &host)
            .replace("{token}", &self.token);
        send(self.port, &request)
    }

    fn post(&self, path: &str, body: &str) -> String {
        let host = format!("127.0.0.1:{}", self.port);
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.token,
            body.len()
        );
        send(self.port, &request)
    }
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.data_dir);
    }
}

fn send(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn status(response: &str) -> u16 {
    response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0)
}

fn json_body(response: &str) -> Value {
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or(response);
    serde_json::from_str(body).unwrap_or_else(|error| panic!("invalid JSON: {error}: {body}"))
}

#[test]
fn rejects_bad_host_origin_and_token() {
    let daemon = start_daemon();

    let bad_host = daemon.request(
        "GET /v1/health HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status(&bad_host), 403);
    assert_eq!(json_body(&bad_host)["error"]["code"], "HOST_FORBIDDEN");

    let bad_origin = daemon.request(
        "GET /v1/health HTTP/1.1\r\nHost: {host}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status(&bad_origin), 403);
    assert_eq!(json_body(&bad_origin)["error"]["code"], "ORIGIN_FORBIDDEN");

    let missing_token =
        daemon.request("GET /v1/health HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    assert_eq!(status(&missing_token), 401);
    assert_eq!(json_body(&missing_token)["error"]["code"], "AUTH_REQUIRED");

    let bad_token = send(
        daemon.port,
        &format!(
            "GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            daemon.port,
            "b".repeat(64)
        ),
    );
    assert_eq!(status(&bad_token), 401);
    assert_eq!(json_body(&bad_token)["error"]["code"], "AUTH_INVALID");

    let null_origin = daemon.request(
        "GET /v1/health HTTP/1.1\r\nHost: {host}\r\nOrigin: null\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status(&null_origin), 403);
    assert_eq!(json_body(&null_origin)["error"]["code"], "ORIGIN_FORBIDDEN");

    let file_origin = daemon.request(
        "GET /v1/health HTTP/1.1\r\nHost: {host}\r\nOrigin: file://\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status(&file_origin), 403);
    assert_eq!(json_body(&file_origin)["error"]["code"], "ORIGIN_FORBIDDEN");
}

#[test]
fn handles_ten_concurrent_clients() {
    let daemon = start_daemon();
    let mut writers = Vec::new();

    for index in 0..10 {
        let port = daemon.port;
        let token = daemon.token.clone();
        writers.push(thread::spawn(move || {
            let body = format!(
                "{{\"namespace\":\"concurrent\",\"type\":\"note\",\"title\":\"writer {index}\",\"tags\":[\"concurrent\"],\"data\":{{\"index\":{index}}}}}"
            );
            let host = format!("127.0.0.1:{port}");
            let request = format!(
                "POST /v1/remember HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let response = send(port, &request);
            assert_eq!(status(&response), 201, "{response}");
            assert!(json_body(&response)["id"].as_str().unwrap().starts_with("mb_"));
        }));
    }

    for writer in writers {
        writer.join().unwrap();
    }

    let body = "{\"namespace\":\"concurrent\",\"limit\":100}";
    let response = daemon.post("/v1/find", body);
    assert_eq!(status(&response), 200, "{response}");
    let page = json_body(&response);
    assert_eq!(page["total"].as_u64(), Some(10));
    assert_eq!(page["items"].as_array().unwrap().len(), 10);
}

#[test]
fn cold_start_is_bounded_on_a_debug_build() {
    let daemon = start_daemon();
    // The runbook budget is <500 ms in release. Debug builds are slower, so
    // this catches pathological startup regressions without flaking CI.
    assert!(
        daemon.startup < Duration::from_secs(5),
        "debug cold start took {:?}",
        daemon.startup
    );
    eprintln!("debug cold start: {:?}", daemon.startup);
}
