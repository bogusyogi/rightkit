//! `rightkit-mesh-admission`: the circle-only HTTP admission callback for your own `iroh-relay`.
//! `POST /admit` answers `200 true` only for the relay's bearer token (`IROH_RELAY_HTTP_BEARER_TOKEN`,
//! at least 32 characters) and an endpoint id in `--allow-file` or holding an unexpired grant in
//! `--grant-file`; everything else is `403 false`. Loopback only (`--bind`, default 127.0.0.1:8081).
//! For registration, eviction and quotas use `rightkit-mesh-relay-admission`.

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rightkit_mesh::mailbox::admission::{Allowlist, GrantList, is_endpoint_id};
use rightkit_mesh::mailbox::server::event;

const TOKEN_ENV: &str = "IROH_RELAY_HTTP_BEARER_TOKEN";
const DEFAULT_BIND: &str = "127.0.0.1:8081";
const MAX_REQUEST_BYTES: usize = 8 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 64;

struct Args {
    allow_file: PathBuf,
    grant_file: Option<PathBuf>,
    bind: SocketAddr,
}

fn parse_args() -> Result<Args, String> {
    let mut allow_file = None;
    let mut grant_file = None;
    let mut bind = DEFAULT_BIND.to_string();
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--allow-file" => allow_file = Some(PathBuf::from(value()?)),
            "--grant-file" => grant_file = Some(PathBuf::from(value()?)),
            "--bind" => bind = value()?,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let bind: SocketAddr = bind.parse().map_err(|_| "--bind: not an address:port")?;
    if !bind.ip().is_loopback() {
        return Err("--bind must be a loopback address".to_string());
    }
    Ok(Args {
        allow_file: allow_file.ok_or("--allow-file is required")?,
        grant_file,
        bind,
    })
}

fn same_secret(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut buffer = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buffer.len() > MAX_REQUEST_BYTES {
            return None;
        }
    }
    String::from_utf8(buffer).ok()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn decide(head: &str, token: &str, list: &Allowlist, grants: Option<&GrantList>) -> bool {
    let mut lines = head.split("\r\n");
    let Some(request_line) = lines.next() else {
        return false;
    };
    let mut parts = request_line.split(' ');
    if parts.next() != Some("POST")
        || parts.next().map(|p| p.split('?').next()) != Some(Some("/admit"))
    {
        return false;
    }
    let mut id = None;
    let mut bearer_ok = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "x-iroh-nodeid" | "x-iroh-endpoint-id" => id = Some(value),
            "authorization" => {
                bearer_ok = value
                    .strip_prefix("Bearer ")
                    .is_some_and(|t| same_secret(t.trim().as_bytes(), token.as_bytes()));
            }
            _ => {}
        }
    }
    bearer_ok
        && id.is_some_and(|id| {
            is_endpoint_id(id)
                && (list.contains(id) || grants.is_some_and(|g| g.admits(id, now_ms())))
        })
}

fn respond(stream: &mut TcpStream, allowed: bool) -> std::io::Result<()> {
    let (status, body) = if allowed {
        ("200 OK", "true")
    } else {
        ("403 Forbidden", "false")
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

fn client_left(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::BrokenPipe
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::TimedOut
            | ErrorKind::WouldBlock
    )
}

fn set_timeouts(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let token = std::env::var(TOKEN_ENV).unwrap_or_default();
    if token.len() < 32 {
        return Err(format!(
            "{TOKEN_ENV} must be set to a secret of at least 32 characters"
        ));
    }
    let list = Arc::new(Allowlist::open(&args.allow_file)?);
    let grants = args
        .grant_file
        .as_deref()
        .map(|path| Arc::new(GrantList::new(path)));
    let token = Arc::new(token);
    let listener = TcpListener::bind(args.bind).map_err(|e| format!("{}: {e}", args.bind))?;
    event("admission.start", 1);
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            active.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (list, grants, token, active) =
            (list.clone(), grants.clone(), token.clone(), active.clone());
        std::thread::spawn(move || {
            if set_timeouts(&stream).is_err() {
                event("admission.timeout_unset", 1);
                active.fetch_sub(1, Ordering::SeqCst);
                return;
            }
            let allowed = read_head(&mut stream)
                .is_some_and(|head| decide(&head, &token, &list, grants.as_deref()));
            event(
                if allowed {
                    "admission.allow"
                } else {
                    "admission.deny"
                },
                1,
            );
            if let Err(error) = respond(&mut stream, allowed)
                && !client_left(error.kind())
            {
                event("admission.respond_failed", 1);
            }
            active.fetch_sub(1, Ordering::SeqCst);
        });
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("rightkit-mesh-admission: {message}");
            ExitCode::FAILURE
        }
    }
}
