//! The tier 1 loopback proxy. A program an agent runs talks plain HTTP to `127.0.0.1`; this adds the credential
//! and sends the request to the one granted host over HTTPS. The program holds a token that is good for this proxy
//! alone, never the credential.
//!
//! * Every request is admitted by the caller's [`Gate`] first: the grant may have run out, been revoked, or the
//!   vault locked since the proxy started.
//! * One host. A request that names another, in its target, is refused.
//! * A redirect is never followed. One that points at another host is refused; one on the same host is handed back
//!   as a path, so following it goes through the gate again.
//! * A credential the service echoes, in any encoding [`scrub`] knows, is removed before the answer leaves. A body
//!   that cannot be searched (compressed) is refused.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::shape::scrub;
use crate::upstream::{method_of, Forward, Reply, Upstream};

const MAX_HEAD_BYTES: u64 = 64 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const MAX_OPEN: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// The header a client may send the proxy token in, besides `Authorization`.
pub const TOKEN_HEADER: &str = "x-ward-proxy-token";

/// What an admitted request is sent with.
pub struct Credential {
    pub header: String,
    pub prefix: String,
    pub secret: Zeroizing<String>,
}

/// The request the gate is asked about.
pub struct Asked<'a> {
    pub method: &'a str,
    /// The path without its query.
    pub path: &'a str,
    pub query: &'a str,
    pub content_type: &'a str,
    pub body: &'a [u8],
}

/// Why a request is not sent: a fixed code and, when the owner is being asked, what ties it to the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    /// The approval request and its six-digit matching code.
    pub approval: Option<(String, String)>,
}

impl From<&'static str> for Refused {
    fn from(code: &'static str) -> Self {
        Refused {
            code,
            approval: None,
        }
    }
}

/// Asked before every request is sent.
pub trait Gate: Send + Sync {
    /// Answers the credential, or why not.
    fn admit(&self, request: &Asked<'_>) -> Result<Credential, Refused>;
    /// A request named another host.
    fn foreign(&self) {}
    /// The status the service answered, or `None` when the request did not come back.
    fn done(&self, _method: &str, _path: &str, _status: Option<u16>) {}
}

/// A running proxy. Dropping it stops it.
pub struct Proxy {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Proxy {
    /// Listen on a free loopback port. `token` must be unguessable: every local user can connect to the port.
    pub fn start(
        host: &str,
        token: &str,
        gate: Arc<dyn Gate>,
        upstream: Arc<dyn Upstream>,
    ) -> io::Result<Proxy> {
        if token.len() < 32 || host.is_empty() || host.contains(['/', '@', ':', ' ']) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            host: host.to_string(),
            token: Zeroizing::new(token.to_string()),
            gate,
            upstream,
            stop: Arc::clone(&stop),
            open: AtomicUsize::new(0),
        });
        std::thread::Builder::new()
            .name("vault-proxy".into())
            .spawn(move || accept(listener, shared))?;
        Ok(Proxy { address, stop })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Stop taking requests. A request already being sent finishes; the gate refuses any other. Does not block.
    pub fn stop(&self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            // Wakes the accept call, which then sees the flag and closes the port.
            let _woken = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Shared {
    host: String,
    token: Zeroizing<String>,
    gate: Arc<dyn Gate>,
    upstream: Arc<dyn Upstream>,
    stop: Arc<AtomicBool>,
    open: AtomicUsize,
}

fn accept(listener: TcpListener, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        if shared.open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN {
            shared.open.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let one = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("vault-proxy-request".into())
            .spawn(move || {
                // A client that went away is its own report.
                let _served = serve(&one, stream);
                one.open.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            shared.open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

struct Incoming {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> Result<Incoming, &'static str> {
    let mut reader = BufReader::new(stream).take(MAX_HEAD_BYTES);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|_| "bad_request")?;
    let mut parts = line.trim_end().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("bad_request");
    };
    if !version.starts_with("HTTP/1.") {
        return Err("bad_request");
    }
    let method = method.to_string();
    let target = target.to_string();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_err(|_| "bad_request")? == 0 {
            return Err("bad_request");
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or("bad_request")?;
        if name.is_empty() || name.contains([' ', '\t']) || headers.len() >= 64 {
            return Err("bad_request");
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    if headers.iter().any(|(n, _)| n == "transfer-encoding") {
        return Err("length_required");
    }
    let lengths: Vec<&str> = headers
        .iter()
        .filter(|(n, _)| n == "content-length")
        .map(|(_, v)| v.as_str())
        .collect();
    let length = match lengths.as_slice() {
        [] => 0,
        [one] => one.parse::<usize>().map_err(|_| "bad_request")?,
        _ => return Err("bad_request"),
    };
    if length > MAX_BODY {
        return Err("too_large");
    }
    let mut body = vec![0u8; length];
    reader.set_limit(length as u64);
    reader.read_exact(&mut body).map_err(|_| "bad_request")?;
    Ok(Incoming {
        method,
        target,
        headers,
        body,
    })
}

/// A path and query that means the same to this proxy, the policy and the service.
pub fn safe_target(target: &str) -> bool {
    let path = target.split('?').next().unwrap_or("");
    let lowered = path.to_ascii_lowercase();
    target.starts_with('/')
        && !target.starts_with("//")
        && target.len() <= 8192
        && target
            .bytes()
            .all(|b| (0x21..0x7f).contains(&b) && !matches!(b, b'\\' | b'#'))
        && !["%2e", "%2f", "%5c", "%25"]
            .iter()
            .any(|e| lowered.contains(e))
        && !path.split('/').any(|s| s == "." || s == "..")
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn holds_token(headers: &[(String, String)], token: &str) -> bool {
    headers.iter().any(|(name, value)| match name.as_str() {
        TOKEN_HEADER => same(value, token),
        "authorization" => value
            .split_once(' ')
            .is_some_and(|(_, given)| same(given.trim(), token)),
        _ => false,
    })
}

/// Request headers that are not passed on: the connection's own, anything that could carry a credential and
/// anything that would let the answer come back unreadable.
fn dropped(name: &str, credential_header: &str) -> bool {
    matches!(
        name,
        "host"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "upgrade"
            | "expect"
            | "content-length"
            | "accept-encoding"
            | "authorization"
            | "cookie"
            // A part of an echoed credential would not be found.
            | "range"
            | "if-range"
            // These change what the service does with a granted method and path.
            | "x-http-method-override"
            | "x-method-override"
            | "x-http-method"
            | "x-original-url"
            | "x-rewrite-url"
            | "forwarded"
            | TOKEN_HEADER
    ) || name.starts_with("proxy-")
        || name.starts_with("x-forwarded-")
        || name.eq_ignore_ascii_case(credential_header)
}

fn refusal(status: u16, code: &str) -> Reply {
    Reply {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: format!("{{\"error\":\"{code}\"}}").into_bytes(),
    }
}

fn write_reply(mut stream: &TcpStream, reply: &Reply) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {} \r\n", reply.status);
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        reply.body.len()
    ));
    stream.write_all(head.as_bytes())?;
    stream.write_all(&reply.body)?;
    stream.flush()
}

fn serve(shared: &Shared, stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    let reply = match read_request(&stream) {
        Ok(request) => answer(shared, request),
        Err(code) => refusal(400, code),
    };
    write_reply(&stream, &reply)
}

fn answer(shared: &Shared, request: Incoming) -> Reply {
    if !holds_token(&request.headers, &shared.token) {
        return refusal(401, "no_token");
    }
    if method_of(&request.method).is_none() {
        return refusal(405, "method");
    }
    // Only origin-form: an absolute URL or an authority would name another host.
    let lowered = request.target.to_ascii_lowercase();
    if ["http://", "https://", "//"]
        .iter()
        .any(|s| lowered.starts_with(s))
    {
        shared.gate.foreign();
        return refusal(400, "target");
    }
    if !safe_target(&request.target) {
        return refusal(400, "target");
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    let path = path.to_string();
    let content_type = request
        .headers
        .iter()
        .find(|(name, _)| name == "content-type")
        .map_or("", |(_, value)| value.as_str());
    let admitted = shared.gate.admit(&Asked {
        method: &request.method,
        path: &path,
        query,
        content_type,
        body: &request.body,
    });
    let credential = match admitted {
        Ok(credential) => credential,
        Err(Refused {
            code,
            approval: Some((request_id, matching)),
        }) => {
            let mut reply = refusal(403, code);
            reply.body = format!(
                "{{\"error\":\"{code}\",\"request_id\":\"{request_id}\",\"code\":\"{matching}\"}}"
            )
            .into_bytes();
            return reply;
        }
        Err(refused) => return refusal(403, refused.code),
    };
    let secret = credential.secret;
    // A value a header cannot carry, or one too short to search for, is never sent.
    if secret.len() < crate::plan::MIN_SECRET_LEN
        || !secret.bytes().all(|b| (0x21..0x7f).contains(&b))
    {
        shared.gate.done(&request.method, &path, None);
        return refusal(502, "secret_unavailable");
    }
    let mut headers: Vec<(String, String)> = request
        .headers
        .iter()
        .filter(|(name, _)| !dropped(name, &credential.header))
        .cloned()
        .collect();
    headers.push(("accept-encoding".into(), "identity".into()));
    let value = Zeroizing::new(format!("{}{}", credential.prefix, secret.as_str()));
    headers.push((credential.header.clone(), value.to_string()));
    let forward = Forward {
        host: shared.host.clone(),
        method: request.method.clone(),
        target: request.target,
        headers,
        body: request.body,
        secrets: vec![secret.clone(), value],
    };
    let sent = shared.upstream.send(&forward);
    let status = sent.as_ref().ok().map(|r| r.status);
    shared.gate.done(&request.method, &path, status);
    match sent {
        Ok(reply) => guard(&shared.host, reply, &secret),
        Err(_) => refusal(502, "transport"),
    }
}

/// The answer with no redirect off the host and no echoed credential.
fn guard(host: &str, reply: Reply, secret: &str) -> Reply {
    let mut headers = Vec::new();
    for (name, value) in reply.headers {
        match name.as_str() {
            "content-encoding" if !value.eq_ignore_ascii_case("identity") => {
                return refusal(502, "response_rejected");
            }
            "connection" | "keep-alive" | "transfer-encoding" | "content-length" | "set-cookie"
            | "trailer" | "upgrade" => {}
            "location" | "content-location" => {
                let path = if value.starts_with('/') && !value.starts_with("//") {
                    Some(value.clone())
                } else {
                    value
                        .strip_prefix("https://")
                        .and_then(|rest| rest.strip_prefix(host))
                        .filter(|rest| rest.starts_with('/'))
                        .map(str::to_string)
                };
                match path {
                    Some(path) => headers.push((name, scrub(&path, secret))),
                    None => return refusal(502, "redirect_refused"),
                }
            }
            "refresh" | "link" if !value.is_empty() => {}
            _ => headers.push((name, scrub(&value, secret))),
        }
    }
    let lossy = String::from_utf8_lossy(&reply.body);
    let clean = scrub(&lossy, secret);
    let body = if clean == lossy {
        reply.body
    } else if std::str::from_utf8(&reply.body).is_ok() {
        clean.into_bytes()
    } else {
        return refusal(502, "response_rejected");
    };
    Reply {
        status: reply.status,
        headers,
        body,
    }
}
