//! Minimal DKG node HTTP client and readiness probe.
//!
//! `check` answers "is a funded node available for a queued job?". `request`
//! carries the verified create/write/finalize/share/publish calls used by the
//! outbox worker. Neither function invents a UAL; success comes only from the
//! node response.

use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use zeroize::Zeroizing;

use crate::db::JobBlocker;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const OPERATION_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Node connection settings. An absent URL is a valid local-first state.
#[derive(Debug, Clone, Default)]
pub struct NodeConfig {
    pub url: Option<String>,
    pub token_file: Option<PathBuf>,
    /// Permit plain `http://` to a non-loopback host. Off by default because
    /// the node bearer token and memory content would travel unencrypted.
    pub allow_insecure_http: bool,
}

impl NodeConfig {
    pub fn new(url: Option<String>, token_file: Option<PathBuf>) -> Self {
        let token_file =
            token_file.or_else(|| std::env::var_os("DKG_TOKEN_FILE").map(PathBuf::from));
        Self {
            url,
            token_file,
            allow_insecure_http: false,
        }
    }

    /// Opt in to plain `http://` for non-loopback node hosts.
    pub fn with_insecure_http(mut self, allow: bool) -> Self {
        self.allow_insecure_http = allow;
        self
    }

    pub fn is_configured(&self) -> bool {
        self.url.is_some()
    }
}

/// One node HTTP response, including non-2xx bodies for structured errors.
#[derive(Debug, Clone)]
pub struct NodeResponse {
    pub status: u16,
    pub body: Value,
}

/// Send one authenticated JSON request to the configured node.
pub fn request(
    config: &NodeConfig,
    method: &str,
    route: &str,
    body: Option<&Value>,
) -> Result<NodeResponse, String> {
    let url = config
        .url
        .as_deref()
        .ok_or_else(|| "no DKG node is configured".to_owned())?;
    let url = HttpUrl::parse_node(url, config.allow_insecure_http)?;
    let token = match config.token_file.as_deref() {
        Some(path) => Some(read_node_token(path)?),
        None => None,
    };
    let (status, body) = send_json(
        &url,
        method,
        route,
        token.as_deref().map(String::as_str),
        body,
        OPERATION_TIMEOUT,
    )?;
    Ok(NodeResponse { status, body })
}

/// Readiness of the configured node for a queued job.
#[derive(Debug, Clone)]
pub enum Readiness {
    Ready,
    Unavailable { code: &'static str, message: String },
    FundingRequired { message: String },
}

impl Readiness {
    /// Convert a non-ready state into the durable blocker stored on the job.
    pub fn blocker(&self) -> Option<JobBlocker> {
        match self {
            Self::Ready => None,
            Self::Unavailable { code, message } => Some(JobBlocker {
                code,
                message: message.clone(),
            }),
            Self::FundingRequired { message } => Some(JobBlocker {
                code: "funding_required",
                message: message.clone(),
            }),
        }
    }
}

/// Probe the configured node without mutating anything.
pub fn check(config: &NodeConfig) -> Readiness {
    let Some(url) = config.url.as_deref() else {
        return Readiness::Unavailable {
            code: "node_unavailable",
            message: "no DKG node is configured; the job is queued for a later run".to_owned(),
        };
    };

    let url = match HttpUrl::parse_node(url, config.allow_insecure_http) {
        Ok(url) => url,
        Err(message) => {
            return Readiness::Unavailable {
                code: "node_unavailable",
                message,
            };
        }
    };

    match send_json(&url, "GET", "/api/status", None, None, PROBE_TIMEOUT) {
        Ok((status, _)) if (200..300).contains(&status) => {}
        Ok((status, _)) => {
            return Readiness::Unavailable {
                code: "node_unavailable",
                message: format!("DKG node status endpoint returned HTTP {status}"),
            };
        }
        Err(message) => {
            return Readiness::Unavailable {
                code: "node_unavailable",
                message,
            };
        }
    }

    let token = match config.token_file.as_deref() {
        Some(path) => match read_node_token(path) {
            Ok(token) => Some(token),
            Err(message) => {
                return Readiness::Unavailable {
                    code: "node_unavailable",
                    message,
                };
            }
        },
        None => None,
    };

    let balances = match send_json(
        &url,
        "GET",
        "/api/wallets/balances",
        token.as_deref().map(String::as_str),
        None,
        PROBE_TIMEOUT,
    ) {
        Ok((200, value)) => value,
        Ok((status, _)) if status == 401 || status == 403 => {
            return Readiness::Unavailable {
                code: "node_unavailable",
                message: "DKG node rejected the configured token".to_owned(),
            };
        }
        Ok((status, _)) => {
            return Readiness::Unavailable {
                code: "node_unavailable",
                message: format!("DKG node balances endpoint returned HTTP {status}"),
            };
        }
        Err(message) => {
            return Readiness::Unavailable {
                code: "node_unavailable",
                message,
            };
        }
    };

    let entries = balances
        .get("balances")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let eth = sum_balance(&entries, "eth");
    let trac = sum_balance(&entries, "trac");
    let symbol = balances
        .get("symbol")
        .and_then(Value::as_str)
        .unwrap_or("TRAC");

    if eth <= 0.0 || trac <= 0.0 {
        Readiness::FundingRequired {
            message: format!(
                "DKG node wallets hold {eth} ETH and {trac} {symbol}; fund the node before running this job"
            ),
        }
    } else {
        Readiness::Ready
    }
}

fn sum_balance(entries: &[Value], field: &str) -> f64 {
    entries
        .iter()
        .filter_map(|entry| {
            let value = entry.get(field)?;
            value
                .as_str()
                .and_then(|text| text.parse::<f64>().ok())
                .or_else(|| value.as_f64())
        })
        .sum()
}

fn read_node_token(path: &std::path::Path) -> Result<Zeroizing<String>, String> {
    let contents = fs::read_to_string(path)
        .map_err(|_| "configured node token file cannot be read".to_owned())?;
    let token = contents
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .ok_or_else(|| "configured node token file is empty".to_owned())?;
    Ok(Zeroizing::new(token.to_owned()))
}

struct HttpUrl {
    host: String,
    port: u16,
    prefix: String,
    https: bool,
}

impl HttpUrl {
    fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim().trim_end_matches('/');
        let (rest, https) = if let Some(rest) = raw.strip_prefix("http://") {
            (rest, false)
        } else if let Some(rest) = raw.strip_prefix("https://") {
            (rest, true)
        } else {
            return Err("node URL must start with http:// or https://".to_owned());
        };
        let default_port = if https { 443 } else { 80 };

        let (authority, prefix) = match rest.split_once('/') {
            Some((authority, path)) => (authority, format!("/{path}")),
            None => (rest, String::new()),
        };
        if authority.is_empty() || authority.contains('@') {
            return Err("node URL has an invalid authority".to_owned());
        }

        let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
            let (host, after) = stripped
                .split_once(']')
                .ok_or_else(|| "node URL has an invalid IPv6 host".to_owned())?;
            let port = match after.strip_prefix(':') {
                Some(port) => port
                    .parse::<u16>()
                    .map_err(|_| "node URL has an invalid port".to_owned())?,
                None if after.is_empty() => default_port,
                None => return Err("node URL has an invalid IPv6 authority".to_owned()),
            };
            (host.to_owned(), port)
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (
                    host.to_owned(),
                    port.parse::<u16>()
                        .map_err(|_| "node URL has an invalid port".to_owned())?,
                ),
                None => (authority.to_owned(), default_port),
            }
        };

        if host.is_empty() {
            return Err("node URL has an empty host".to_owned());
        }

        Ok(Self {
            host,
            port,
            prefix,
            https,
        })
    }

    /// Parse a node URL and refuse plain `http://` to anything but a loopback
    /// host unless the caller explicitly opted in.
    fn parse_node(raw: &str, allow_insecure_http: bool) -> Result<Self, String> {
        let url = Self::parse(raw)?;
        if !url.https && !allow_insecure_http && !url.is_loopback() {
            return Err(format!(
                "refusing plain http:// to non-loopback node host {}; use https:// or pass --allow-insecure-http",
                url.host
            ));
        }
        Ok(url)
    }

    fn is_loopback(&self) -> bool {
        let host = self.host.as_str();
        host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }

    fn socket_addrs(&self) -> Result<Vec<SocketAddr>, String> {
        (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map(|addrs| addrs.collect())
            .map_err(|_| "DKG node host cannot be resolved".to_owned())
    }
}

fn send_json(
    url: &HttpUrl,
    method: &str,
    route: &str,
    token: Option<&str>,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(u16, Value), String> {
    if url.https {
        return send_json_tls(url, method, route, token, body, timeout);
    }

    let addrs = url.socket_addrs()?;
    let mut stream = None;
    for addr in addrs {
        if let Ok(candidate) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            stream = Some(candidate);
            break;
        }
    }
    let mut stream = stream.ok_or_else(|| "DKG node is unreachable".to_owned())?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let path = format!("{}{route}", url.prefix);
    let host_header = if url.port == 80 {
        url.host.clone()
    } else {
        format!("{}:{}", url.host, url.port)
    };
    let body_text = match body {
        Some(body) => Some(
            serde_json::to_string(body)
                .map_err(|_| "DKG node request body could not be serialized".to_owned())?,
        ),
        None => None,
    };

    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: close\r\n"
    );
    if let Some(token) = token {
        request.push_str("Authorization: Bearer ");
        request.push_str(token);
        request.push_str("\r\n");
    }
    if let Some(body) = &body_text {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = &body_text {
        request.push_str(body);
    }

    stream
        .write_all(request.as_bytes())
        .map_err(|_| "DKG node request could not be sent".to_owned())?;

    let mut response = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if response.len() + read > MAX_RESPONSE_BYTES {
                    return Err("DKG node response exceeded the size limit".to_owned());
                }
                response.extend_from_slice(&buffer[..read]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("DKG node response could not be read".to_owned()),
        }
    }

    parse_response(&response)
}

fn send_json_tls(
    url: &HttpUrl,
    method: &str,
    route: &str,
    token: Option<&str>,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(u16, Value), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|_| "DKG node TLS client could not be created".to_owned())?;
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| "DKG node request method is invalid".to_owned())?;
    let target = format!("https://{}:{}{}{route}", url.host, url.port, url.prefix);
    let mut request = client
        .request(method, target)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        let encoded = serde_json::to_string(body)
            .map_err(|_| "DKG node request body could not be serialized".to_owned())?;
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(encoded);
    }

    let response = request
        .send()
        .map_err(|_| "DKG node TLS request failed".to_owned())?;
    let status = response.status().as_u16();
    let text = response
        .text()
        .map_err(|_| "DKG node TLS response could not be read".to_owned())?;
    if text.is_empty() {
        return Ok((status, Value::Null));
    }
    let value = serde_json::from_str(&text)
        .map_err(|_| "DKG node returned a non-JSON response".to_owned())?;
    Ok((status, value))
}

fn parse_response(response: &[u8]) -> Result<(u16, Value), String> {
    let header_end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "DKG node returned a malformed HTTP response".to_owned())?;
    let header = String::from_utf8_lossy(&response[..header_end]);
    let body = &response[header_end + 4..];

    let mut lines = header.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| "DKG node returned an empty HTTP response".to_owned())?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "DKG node returned an invalid HTTP status".to_owned())?;

    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse::<usize>().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.eq_ignore_ascii_case("chunked")
        {
            chunked = true;
        }
    }

    let body = if chunked {
        decode_chunked(body)?
    } else if let Some(length) = content_length {
        if length > body.len() {
            return Err("DKG node response is truncated".to_owned());
        }
        body[..length].to_vec()
    } else {
        body.to_vec()
    };

    if body.is_empty() {
        return Ok((status, Value::Null));
    }
    let value = serde_json::from_slice(&body)
        .map_err(|_| "DKG node returned a non-JSON response".to_owned())?;
    Ok((status, value))
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| "DKG node sent a malformed chunked response".to_owned())?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]);
        let size = usize::from_str_radix(size_text.trim(), 16)
            .map_err(|_| "DKG node sent an invalid chunk size".to_owned())?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(output);
        }
        if rest.len() < size + 2 {
            return Err("DKG node sent a truncated chunk".to_owned());
        }
        output.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::{HttpUrl, NodeConfig, check, decode_chunked, parse_response, request};

    #[test]
    fn parses_http_urls() {
        let url = HttpUrl::parse("http://127.0.0.1:9200").unwrap();
        assert_eq!(url.host, "127.0.0.1");
        assert_eq!(url.port, 9200);
        assert_eq!(url.prefix, "");

        let url = HttpUrl::parse("http://localhost:9200/base/").unwrap();
        assert_eq!(url.prefix, "/base");

        let url = HttpUrl::parse("https://node.example").unwrap();
        assert!(url.https);
        assert_eq!(url.port, 443);
        assert!(HttpUrl::parse("ftp://node.example").is_err());
    }

    #[test]
    fn parses_content_length_and_chunked_responses() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
        let (status, value) = parse_response(response).unwrap();
        assert_eq!(status, 200);
        assert_eq!(value["ok"], true);

        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"a\":\r\n2\r\n1}\r\n0\r\n\r\n";
        let (_, value) = parse_response(chunked).unwrap();
        assert_eq!(value["a"], 1);
    }

    #[test]
    fn plain_http_is_loopback_only_unless_opted_in() {
        for allowed in [
            "http://127.0.0.1:9200",
            "http://localhost:9200",
            "http://LOCALHOST",
            "http://[::1]:9200",
            "https://node.example",
            "https://203.0.113.7:8443",
        ] {
            assert!(HttpUrl::parse_node(allowed, false).is_ok(), "{allowed}");
        }
        for refused in [
            "http://node.example",
            "http://203.0.113.7:9200",
            "http://[2001:db8::1]:9200",
            "http://localhost.evil.example",
            "http://127.0.0.1.nip.io",
        ] {
            let error = HttpUrl::parse_node(refused, false).err().expect(refused);
            assert!(error.contains("--allow-insecure-http"), "{error}");
            assert!(HttpUrl::parse_node(refused, true).is_ok(), "{refused}");
        }
    }

    #[test]
    fn request_refuses_remote_plain_http_before_connecting() {
        let config = NodeConfig {
            url: Some("http://node.example:9200".to_owned()),
            token_file: None,
            allow_insecure_http: false,
        };
        let error = request(&config, "GET", "/api/status", None).unwrap_err();
        assert!(error.contains("--allow-insecure-http"), "{error}");
        let readiness = check(&config);
        let blocker = readiness.blocker().expect("http must not be ready");
        assert_eq!(blocker.code, "node_unavailable");
        assert!(blocker.message.contains("--allow-insecure-http"));
    }

    #[test]
    fn rejects_truncated_chunks() {
        assert!(decode_chunked(b"5\r\nab").is_err());
    }
}
