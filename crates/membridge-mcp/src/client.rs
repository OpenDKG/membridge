//! Minimal loopback HTTP client for the membridge daemon.
//!
//! This crate deliberately does not link the daemon's SQLite stack. It talks
//! only to `127.0.0.1` / `localhost` over HTTP and reads the per-session token
//! from a file or environment variable. Tokens are never logged.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use zeroize::Zeroizing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// Structured failure from the daemon or the transport.
#[derive(Debug, Clone)]
pub struct ClientError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ClientError {
    fn transport(message: impl Into<String>) -> Self {
        Self {
            status: 0,
            code: "TRANSPORT".to_owned(),
            message: message.into(),
        }
    }
}

/// The subset of the daemon contract used by the five MCP tools.
pub trait DaemonClient {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ClientError>;
}

/// Token source resolved once at startup, read fresh on each request.
enum TokenSource {
    Env(Zeroizing<String>),
    File(PathBuf),
}

impl TokenSource {
    fn resolve(explicit_file: Option<&Path>) -> Result<Self, String> {
        if let Some(path) = explicit_file {
            return Ok(Self::File(path.to_path_buf()));
        }
        if let Ok(token) = std::env::var("MEMBRIDGE_TOKEN") {
            let token = token.trim().to_owned();
            if !token.is_empty() {
                return Ok(Self::Env(Zeroizing::new(token)));
            }
        }
        if let Some(path) = std::env::var_os("MEMBRIDGE_TOKEN_FILE") {
            return Ok(Self::File(PathBuf::from(path)));
        }
        Ok(Self::File(default_token_path()?))
    }

    fn read(&self) -> Result<Zeroizing<String>, ClientError> {
        match self {
            Self::Env(token) => Ok(Zeroizing::new(token.to_string())),
            Self::File(path) => {
                let contents = fs::read_to_string(path).map_err(|_| {
                    ClientError::transport(
                        "session token file is unavailable; is membridged running?",
                    )
                })?;
                let token = contents
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty() && !line.starts_with('#'))
                    .ok_or_else(|| ClientError::transport("session token file is empty"))?;
                Ok(Zeroizing::new(token.to_owned()))
            }
        }
    }
}

fn default_token_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
            })
            .ok_or_else(|| "no LOCALAPPDATA directory; pass --token-file".to_owned())?;
        Ok(base.join("membridge").join("session.token"))
    }

    #[cfg(not(windows))]
    {
        if let Some(base) = std::env::var_os("XDG_DATA_HOME") {
            return Ok(PathBuf::from(base).join("membridge").join("session.token"));
        }
        let home = std::env::var_os("HOME").ok_or_else(|| {
            "no HOME directory; pass --token-file or set MEMBRIDGE_TOKEN".to_owned()
        })?;
        Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("membridge")
            .join("session.token"))
    }
}

/// HTTP client bound to one loopback daemon.
pub struct HttpDaemonClient {
    host: String,
    port: u16,
    token: TokenSource,
}

impl HttpDaemonClient {
    pub fn new(base_url: &str, token_file: Option<&Path>) -> Result<Self, String> {
        let (host, port) = parse_loopback_url(base_url)?;
        Ok(Self {
            host,
            port,
            token: TokenSource::resolve(token_file)?,
        })
    }
}

impl DaemonClient for HttpDaemonClient {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ClientError> {
        let token = self.token.read()?;
        let mut stream = connect(&self.host, self.port)?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

        let body_text = match body {
            Some(value) => Some(
                serde_json::to_string(value)
                    .map_err(|_| ClientError::transport("request body could not be serialized"))?,
            ),
            None => None,
        };

        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nAccept: application/json\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
            self.host,
            self.port,
            token.as_str()
        );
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
            .map_err(|_| ClientError::transport("request to membridged failed"))?;

        let mut response = Vec::new();
        let mut buffer = [0_u8; 8192];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    if response.len() + read > MAX_RESPONSE_BYTES {
                        return Err(ClientError::transport("membridged response is too large"));
                    }
                    response.extend_from_slice(&buffer[..read]);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    return Err(ClientError::transport("response from membridged failed"));
                }
            }
        }

        parse_response(&response)
    }
}

fn connect(host: &str, port: u16) -> Result<TcpStream, ClientError> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| ClientError::transport("loopback daemon address cannot be resolved"))?
        .collect();
    for addr in addrs {
        if let Ok(stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            return Ok(stream);
        }
    }
    Err(ClientError::transport(
        "membridged is unreachable on the configured loopback URL",
    ))
}

fn parse_loopback_url(raw: &str) -> Result<(String, u16), String> {
    let raw = raw.trim().trim_end_matches('/');
    let rest = raw
        .strip_prefix("http://")
        .ok_or_else(|| "base URL must start with http://".to_owned())?;
    let (authority, path) = match rest.split_once('/') {
        Some((authority, _)) => (authority, true),
        None => (rest, false),
    };
    if path {
        return Err("base URL must not contain a path".to_owned());
    }
    let (host, port) = authority
        .rsplit_once(':')
        .ok_or_else(|| "base URL must include a port".to_owned())?;
    if host != "127.0.0.1" && host != "localhost" {
        return Err("base URL must point at 127.0.0.1 or localhost".to_owned());
    }
    let port = port
        .parse::<u16>()
        .map_err(|_| "base URL has an invalid port".to_owned())?;
    Ok((host.to_owned(), port))
}

fn parse_response(response: &[u8]) -> Result<Value, ClientError> {
    let header_end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| ClientError::transport("membridged returned a malformed response"))?;
    let header = String::from_utf8_lossy(&response[..header_end]);
    let body = &response[header_end + 4..];

    let mut lines = header.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| ClientError::transport("membridged returned an empty response"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| ClientError::transport("membridged returned an invalid status"))?;

    let mut content_length = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse::<usize>().ok();
        }
    }
    let body = match content_length {
        Some(length) if length <= body.len() => &body[..length],
        Some(_) => {
            return Err(ClientError::transport(
                "membridged returned a truncated response",
            ));
        }
        None => body,
    };

    let value: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body)
            .map_err(|_| ClientError::transport("membridged returned non-JSON data"))?
    };

    if (200..300).contains(&status) {
        return Ok(value);
    }

    let code = value
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("HTTP_ERROR")
        .to_owned();
    let message = value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("membridged request failed")
        .to_owned();
    Err(ClientError {
        status,
        code,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::parse_loopback_url;

    #[test]
    fn accepts_only_loopback_urls() {
        assert_eq!(
            parse_loopback_url("http://127.0.0.1:47192").unwrap(),
            ("127.0.0.1".to_owned(), 47192)
        );
        assert_eq!(
            parse_loopback_url("http://localhost:1234/").unwrap(),
            ("localhost".to_owned(), 1234)
        );
        assert!(parse_loopback_url("http://10.0.0.1:47192").is_err());
        assert!(parse_loopback_url("https://127.0.0.1:47192").is_err());
        assert!(parse_loopback_url("http://127.0.0.1").is_err());
        assert!(parse_loopback_url("http://127.0.0.1:47192/v1").is_err());
    }
}
