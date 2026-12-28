//! Minimal synchronous HTTP/1.1 transport helper using only `std::net::TcpStream`
//! so contract tests can exercise real loopback wire traffic without adding async/HTTP crates.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::ClientError;

/// Outgoing HTTP request descriptor produced by client builders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// HTTP method (`GET`, `POST`, etc.).
    pub method: &'static str,
    /// Request target including path and optional query string.
    pub target: String,
    /// Lowercase HTTP headers.
    pub headers: BTreeMap<String, String>,
    /// Raw request body bytes.
    pub body: Vec<u8>,
}

/// Incoming HTTP response bytes and lowercase headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Lowercase HTTP headers (first occurrence preserved for single-value headers).
    pub headers: BTreeMap<String, String>,
    /// Raw response body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Looks up a header value case-insensitively.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// Sends an [`HttpRequest`] to a plain HTTP/1.1 endpoint (`host:port`) with strict framing checks.
///
/// If the connection closes before `Content-Length` bytes are received, returns
/// `Err(ClientError::Transport("truncated body ..."))` rather than silently accepting a partial body.
pub fn send_http_request(addr: &str, req: &HttpRequest) -> Result<HttpResponse, ClientError> {
    let mut stream = TcpStream::connect(addr)
        .map_err(|e| ClientError::Transport(format!("connect {addr} failed: {e}")))?;
    let timeout = Some(Duration::from_secs(5));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n",
        req.method, req.target
    );
    for (k, v) in &req.headers {
        if matches!(k.as_str(), "host" | "connection" | "content-length") {
            continue;
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    if !req.body.is_empty() || req.method == "POST" {
        use std::fmt::Write as _;
        let _ = write!(head, "content-length: {}\r\n", req.body.len());
    }
    head.push_str("\r\n");

    stream
        .write_all(head.as_bytes())
        .map_err(|e| ClientError::Transport(format!("write headers failed: {e}")))?;
    if !req.body.is_empty() {
        stream
            .write_all(&req.body)
            .map_err(|e| ClientError::Transport(format!("write body failed: {e}")))?;
    }
    stream
        .flush()
        .map_err(|e| ClientError::Transport(format!("flush failed: {e}")))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| ClientError::Transport(format!("read failed: {e}")))?;

    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<HttpResponse, ClientError> {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| ClientError::Transport("missing HTTP header terminator".to_owned()))?;
    let head = std::str::from_utf8(&raw[..sep])
        .map_err(|_| ClientError::Transport("non-UTF-8 HTTP response headers".to_owned()))?;
    let body = raw[sep + 4..].to_vec();

    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| ClientError::Transport("missing HTTP status line".to_owned()))?;
    let status_str = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| ClientError::Transport(format!("malformed status line: {status_line}")))?;
    let status = status_str
        .parse::<u16>()
        .map_err(|_| ClientError::Transport(format!("invalid status code: {status_str}")))?;

    let mut headers = BTreeMap::new();
    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            return Err(ClientError::Transport(format!(
                "malformed header line: {line}"
            )));
        };
        let key = name.trim().to_ascii_lowercase();
        let value = val.trim().to_owned();
        // Multiple Range/Content-Range headers are ambiguous and rejected by callers.
        headers
            .entry(key)
            .and_modify(|existing: &mut String| {
                existing.push_str(", ");
                existing.push_str(&value);
            })
            .or_insert(value);
    }

    if let Some(cl_raw) = headers.get("content-length") {
        let expected_len = cl_raw
            .parse::<usize>()
            .map_err(|_| ClientError::Transport(format!("invalid Content-Length: {cl_raw}")))?;
        if body.len() != expected_len {
            return Err(ClientError::Transport(format!(
                "truncated or mismatched body: expected {expected_len} bytes, got {}",
                body.len()
            )));
        }
    }

    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}
