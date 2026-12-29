//! Minimal blocking HTTP/1.1 client over loopback `TcpStream`. Every call has an
//! explicit deadline: a request that never answers is a failed step, not a hang.
use crate::util::{err, Result};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    /// Every response header in wire order, names lowercased, values trimmed. Repeated headers appear repeatedly.
    pub headers: Vec<(String, String)>,
}

impl Response {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// First value of the response header `name` (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Every value of the response header `name` (case-insensitive), in wire order.
    pub fn header_all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// One request. `auth` is the full `Authorization` header value when present.
pub fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth: Option<&str>,
    body: Option<&str>,
    timeout: Duration,
) -> Result<Response> {
    request_with(addr, method, path, auth, &[], body, timeout)
}

fn header_ok(text: &str) -> bool {
    !text.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
}

/// Like [`request`] with custom request headers. `headers` are written after the defaults; a `Host`, `Connection`,
/// `Accept`, `Content-Length` or `Authorization` (when `auth` is given) entry replaces the default of that name, and
/// a `Content-Type` entry replaces the JSON default sent with a body. A name or value holding CR, LF or NUL, or a
/// name that is empty or holds `:`, is refused. The response carries every header in [`Response::headers`].
pub fn request_with(
    addr: SocketAddr,
    method: &str,
    path: &str,
    auth: Option<&str>,
    headers: &[(&str, &str)],
    body: Option<&str>,
    timeout: Duration,
) -> Result<Response> {
    for (name, value) in headers {
        if name.is_empty() || name.contains(':') || !header_ok(name) || !header_ok(value) {
            return err(format!("header `{name}` is not a plain header"));
        }
    }
    let custom = |name: &str| headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    if !addr.ip().is_loopback() {
        return err(format!(
            "QA control endpoint must be loopback, received {addr}"
        ));
    }
    let deadline = Instant::now() + timeout;
    let mut s = TcpStream::connect_timeout(&addr, timeout.min(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(timeout))?;
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    if !custom("host") {
        head.push_str(&format!("Host: {addr}\r\n"));
    }
    if !custom("connection") {
        head.push_str("Connection: close\r\n");
    }
    if !custom("accept") {
        head.push_str("Accept: */*\r\n");
    }
    if let Some(a) = auth.filter(|_| !custom("authorization")) {
        head.push_str(&format!("Authorization: {a}\r\n"));
    }
    let payload = body.unwrap_or("");
    if body.is_some() {
        if !custom("content-type") {
            head.push_str("Content-Type: application/json\r\n");
        }
        if !custom("content-length") {
            head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    s.write_all(payload.as_bytes())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return err(format!(
                "{method} {path} exceeded {}ms",
                timeout.as_millis()
            ));
        }
        s.set_read_timeout(Some(left))?;
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() + n > MAX_RESPONSE_BYTES {
                    return err(format!(
                        "{method} {path} response is larger than {MAX_RESPONSE_BYTES} bytes"
                    ));
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return err(format!(
                    "{method} {path} exceeded {}ms",
                    timeout.as_millis()
                ))
            }
            Err(e) => return Err(e.into()),
        }
    }
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| crate::util::Error("malformed HTTP response".into()))?;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let content_type = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-type:")
                .map(|v| v.trim().to_string())
        })
        .unwrap_or_default();
    let headers = parse_headers(&head);
    let raw = &buf[split + 4..];
    let transfer = headers
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
        .map(|(_, v)| v.to_ascii_lowercase());
    let body = match transfer.as_deref() {
        None => raw.to_vec(),
        // A HEAD answer names the encoding but carries no body.
        Some(_) if method.eq_ignore_ascii_case("HEAD") => Vec::new(),
        Some(v) if v.rsplit(',').next().map(str::trim) == Some("chunked") => decode_chunked(raw)?,
        Some(_) => {
            return err(format!(
                "{method} {path} uses a transfer-encoding this client cannot read"
            ))
        }
    };
    Ok(Response {
        status,
        content_type,
        body,
        headers,
    })
}

/// Largest response read from a loopback peer; a larger one is an error, not a buffer.
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

fn parse_headers(head: &str) -> Vec<(String, String)> {
    head.lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect()
}

/// Removes the HTTP/1.1 `chunked` framing; trailers after the last chunk are ignored.
fn decode_chunked(mut raw: &[u8]) -> Result<Vec<u8>> {
    let bad = || crate::util::Error("malformed chunked HTTP response".into());
    let mut out = Vec::new();
    loop {
        let line_end = raw.windows(2).position(|w| w == b"\r\n").ok_or_else(bad)?;
        let size_text = std::str::from_utf8(&raw[..line_end]).map_err(|_| bad())?;
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| bad())?;
        raw = &raw[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if raw.len() < size.saturating_add(2) || !raw[size..].starts_with(b"\r\n") {
            return Err(bad());
        }
        out.extend_from_slice(&raw[..size]);
        raw = &raw[size + 2..];
    }
}

pub fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

pub fn port_open(port: u16) -> bool {
    TcpStream::connect_timeout(&loopback(port), Duration::from_millis(250)).is_ok()
}

#[cfg(test)]
mod chunked_tests {
    use super::*;

    #[test]
    fn chunked_framing_is_removed_and_a_truncated_body_is_refused() {
        let body = decode_chunked(b"4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\nX-Trailer: 1\r\n\r\n");
        assert_eq!(body.unwrap(), b"Wikipedia".to_vec());
        assert!(decode_chunked(b"4\r\nWi").is_err());
        assert!(decode_chunked(b"zz\r\nabc\r\n0\r\n\r\n").is_err());
    }
}
