//! The only network surface: `GET`/`HEAD /s/<lease>` on 127.0.0.1.

use std::collections::HashMap;
use std::io::SeekFrom;
use std::sync::Arc;

use anyhow::bail;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use super::State;

/// Read buffer size for loopback media streaming (reduces syscall overhead for high-bitrate 4K seeks/reads).
const STREAM_COPY_BUF_BYTES: usize = 256 * 1024;

pub(super) async fn serve_http(listener: TcpListener, state: Arc<State>) {
    let permits = Arc::new(Semaphore::new(state.limits.max_connections));
    loop {
        let (socket, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                // Out of file handles, most likely: asking again at once would only spin.
                eprintln!("stream-server: accept failed: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        if let Err(e) = socket.set_nodelay(true) {
            eprintln!("stream-server: set_nodelay failed: {e}");
        }
        let Ok(permit) = permits.clone().acquire_owned().await else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connection(socket, &state).await {
                eprintln!("stream-server: connection ended with an error: {e:#}");
            }
            drop(permit);
        });
    }
}

#[derive(Debug, PartialEq)]
struct Head {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

/// Parses a request head (everything before the blank line). Duplicate headers keep the first value, except that
/// a duplicate `Host`, `Origin` or `Range` makes the request invalid.
fn parse_head(text: &str) -> Option<Head> {
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let version = first.next()?;
    if first.next().is_some() || !version.starts_with("HTTP/1.") {
        return None;
    }
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() || name.contains(' ') {
            return None;
        }
        let value = value.trim().to_owned();
        if headers.contains_key(&name) {
            if matches!(name.as_str(), "host" | "origin" | "range") {
                return None;
            }
            continue;
        }
        headers.insert(name, value);
    }
    Some(Head {
        method,
        path,
        headers,
    })
}

#[derive(Debug, PartialEq)]
enum RangeSpec {
    Full,
    Part(u64, u64),
    Unsatisfiable,
}

/// One `bytes=` range against a file of `len` bytes. Multiple ranges are not served (the whole file is).
fn parse_range(header: Option<&String>, len: u64) -> RangeSpec {
    let Some(h) = header else {
        return RangeSpec::Full;
    };
    let Some(spec) = h.trim().strip_prefix("bytes=") else {
        return RangeSpec::Full;
    };
    if spec.contains(',') {
        return RangeSpec::Full;
    }
    let Some((a, b)) = spec.split_once('-') else {
        return RangeSpec::Unsatisfiable;
    };
    let (a, b) = (a.trim(), b.trim());
    if len == 0 {
        return RangeSpec::Unsatisfiable;
    }
    if a.is_empty() {
        let Ok(n) = b.parse::<u64>() else {
            return RangeSpec::Unsatisfiable;
        };
        if n == 0 {
            return RangeSpec::Unsatisfiable;
        }
        return RangeSpec::Part(len.saturating_sub(n), len - 1);
    }
    let Ok(start) = a.parse::<u64>() else {
        return RangeSpec::Unsatisfiable;
    };
    if start >= len {
        return RangeSpec::Unsatisfiable;
    }
    let end = if b.is_empty() {
        len - 1
    } else {
        match b.parse::<u64>() {
            Ok(e) if e >= start => e.min(len - 1),
            _ => return RangeSpec::Unsatisfiable,
        }
    };
    RangeSpec::Part(start, end)
}

/// Why a request is refused before any file is touched, or the lease it names.
#[derive(Debug, PartialEq)]
enum Verdict {
    Refuse(u16, &'static str),
    Lease(String),
}

fn check(head: &Head, port: u16) -> Verdict {
    if head.headers.contains_key("origin") {
        return Verdict::Refuse(403, "Forbidden");
    }
    let expected_host = format!("127.0.0.1:{port}");
    if head.headers.get("host").map(String::as_str) != Some(expected_host.as_str()) {
        return Verdict::Refuse(403, "Forbidden");
    }
    if head.method != "GET" && head.method != "HEAD" {
        return Verdict::Refuse(405, "Method Not Allowed");
    }
    match head.path.strip_prefix("/s/") {
        Some(lease)
            if lease.len() == 64
                && lease
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Verdict::Lease(lease.to_owned())
        }
        _ => Verdict::Refuse(404, "Not Found"),
    }
}

async fn read_head(socket: &mut TcpStream, max: usize) -> anyhow::Result<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            bail!("closed");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            buf.truncate(end);
            return Ok(String::from_utf8(buf)?);
        }
        if buf.len() > max {
            bail!("head too large");
        }
    }
}

async fn respond(
    socket: &mut TcpStream,
    status: u16,
    reason: &str,
    extra: &[(&str, String)],
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n");
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !extra
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-length"))
    {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    socket.write_all(head.as_bytes()).await
}

fn content_type(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    match lower.rsplit('.').next() {
        Some("mkv") => "video/x-matroska",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("ts") => "video/mp2t",
        Some("mov") => "video/quicktime",
        _ => "application/octet-stream",
    }
}

async fn handle_connection(mut socket: TcpStream, state: &Arc<State>) -> anyhow::Result<()> {
    let read = read_head(&mut socket, state.limits.max_head_bytes);
    let text = match tokio::time::timeout(state.limits.head_timeout, read).await {
        Ok(Ok(t)) => t,
        _ => return Ok(()),
    };
    let Some(head) = parse_head(&text) else {
        respond(&mut socket, 400, "Bad Request", &[]).await?;
        return Ok(());
    };
    let lease = match check(&head, state.port) {
        Verdict::Refuse(code, reason) => {
            respond(&mut socket, code, reason, &[]).await?;
            return Ok(());
        }
        Verdict::Lease(l) => l,
    };
    let entry = state.leases.lock().await.get(&lease).cloned();
    let Some(entry) = entry else {
        respond(&mut socket, 404, "Not Found", &[]).await?;
        return Ok(());
    };
    let len = entry.length;
    let ctype = content_type(&entry.file_name);
    let (status, reason, start, end) = match parse_range(head.headers.get("range"), len) {
        RangeSpec::Full => (200, "OK", 0, len.saturating_sub(1)),
        RangeSpec::Part(a, b) => (206, "Partial Content", a, b),
        RangeSpec::Unsatisfiable => {
            respond(
                &mut socket,
                416,
                "Range Not Satisfiable",
                &[("Content-Range", format!("bytes */{len}"))],
            )
            .await?;
            return Ok(());
        }
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let mut headers = vec![
        ("Content-Type", ctype.to_owned()),
        ("Accept-Ranges", "bytes".to_owned()),
        ("Content-Length", count.to_string()),
    ];
    if status == 206 {
        headers.push(("Content-Range", format!("bytes {start}-{end}/{len}")));
    }
    respond(&mut socket, status, reason, &headers).await?;
    if head.method == "HEAD" || count == 0 {
        return Ok(());
    }
    let mut stream = entry.handle.clone().stream(entry.file_id).await?;
    stream.seek(SeekFrom::Start(start)).await?;
    let body = stream.take(count);
    let mut buffered = BufReader::with_capacity(STREAM_COPY_BUF_BYTES, body);
    tokio::io::copy_buf(&mut buffered, &mut socket).await?;
    socket.shutdown().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn head(raw: &str) -> Head {
        parse_head(raw).expect("valid head")
    }

    // rk-test: pure
    #[test]
    fn web_origins_and_foreign_hosts_are_refused() {
        let lease = "a".repeat(64);
        let ok = head(&format!(
            "GET /s/{lease} HTTP/1.1\r\nHost: 127.0.0.1:4000\r\nRange: bytes=0-"
        ));
        assert_eq!(check(&ok, 4000), Verdict::Lease(lease.clone()));

        let origin = head(&format!(
            "GET /s/{lease} HTTP/1.1\r\nHost: 127.0.0.1:4000\r\nOrigin: https://evil.example"
        ));
        assert_eq!(check(&origin, 4000), Verdict::Refuse(403, "Forbidden"));
        let null_origin = head(&format!(
            "GET /s/{lease} HTTP/1.1\r\nHost: 127.0.0.1:4000\r\nOrigin: null"
        ));
        assert_eq!(check(&null_origin, 4000), Verdict::Refuse(403, "Forbidden"));

        for host in [
            "localhost:4000",
            "127.0.0.1:4001",
            "127.0.0.1",
            "evil.example",
        ] {
            let h = head(&format!("GET /s/{lease} HTTP/1.1\r\nHost: {host}"));
            assert_eq!(check(&h, 4000), Verdict::Refuse(403, "Forbidden"), "{host}");
        }
        let no_host = head(&format!("GET /s/{lease} HTTP/1.1"));
        assert_eq!(check(&no_host, 4000), Verdict::Refuse(403, "Forbidden"));

        let post = head(&format!("POST /s/{lease} HTTP/1.1\r\nHost: 127.0.0.1:4000"));
        assert_eq!(
            check(&post, 4000),
            Verdict::Refuse(405, "Method Not Allowed")
        );
        for path in [
            "/",
            "/s/",
            "/s/../etc",
            "/s/ABC",
            &format!("/s/{lease}/x"),
            &format!("/s/{lease}?x"),
        ] {
            let h = head(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:4000"));
            assert_eq!(check(&h, 4000), Verdict::Refuse(404, "Not Found"), "{path}");
        }
        // Two Host or Origin headers are a malformed request.
        assert!(parse_head("GET / HTTP/1.1\r\nHost: a\r\nHost: b").is_none());
        assert!(parse_head("GET / HTTP/1.1\r\nOrigin: a\r\norigin: b").is_none());
        assert!(parse_head("GET / FTP/1.0").is_none());
    }

    // rk-test: pure
    #[test]
    fn ranges() {
        let r = |s: &str| parse_range(Some(&s.to_owned()), 1000);
        assert_eq!(parse_range(None, 1000), RangeSpec::Full);
        assert_eq!(r("bytes=0-"), RangeSpec::Part(0, 999));
        assert_eq!(r("bytes=100-199"), RangeSpec::Part(100, 199));
        assert_eq!(r("bytes=900-5000"), RangeSpec::Part(900, 999));
        assert_eq!(r("bytes=-100"), RangeSpec::Part(900, 999));
        assert_eq!(r("bytes=-5000"), RangeSpec::Part(0, 999));
        assert_eq!(r("bytes=1000-"), RangeSpec::Unsatisfiable);
        assert_eq!(r("bytes=5-4"), RangeSpec::Unsatisfiable);
        assert_eq!(r("bytes=-0"), RangeSpec::Unsatisfiable);
        assert_eq!(r("bytes=x-"), RangeSpec::Unsatisfiable);
        assert_eq!(r("bytes=0-1,5-6"), RangeSpec::Full);
        assert_eq!(r("items=0-1"), RangeSpec::Full);
    }

    // rk-test: pure
    #[test]
    fn content_types() {
        assert_eq!(content_type("Film.MKV"), "video/x-matroska");
        assert_eq!(content_type("a.mp4"), "video/mp4");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
