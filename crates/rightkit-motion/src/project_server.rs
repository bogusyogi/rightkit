//! Loopback HTTP host for one Motion composition project (feature `server`; donor: GenRight
//! `genright-engine/src/motion_server.rs`). Managed headless Chrome
//! (`rightkit-browser`) loads the project from `http://127.0.0.1:<port>/<entry>`; this server
//! serves the project files, injects the caller's page runtime into the entry page, swaps remote
//! script URLs for caller-supplied copies (so renders are reproducible), and takes `/__hf/log` posts.
//!
//! The app owns the policy ([`Injection`]: its runtime script and its script swaps);
//! [`serve`] returns a [`Handle`] with the page URL, the posted logs and `shutdown`.
//! [`Injection::deterministic`] is the Motion default (the bundled `hf-runtime.js` plus a GSAP swap).
//!
//! It binds 127.0.0.1 only, answers only requests whose `Host` is its own origin (a DNS-rebinding
//! guard), and never serves a path outside the project directory (lexically or through a link).

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The deterministic runtime injected into every composition entry page.
pub const RUNTIME_JS: &str = include_str!("assets/hf-runtime.js");
const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const MAX_LOGS: usize = 200;

/// One answer, before it is written to the socket.
pub struct Reply {
    pub status: u16,
    pub mime: &'static str,
    pub extra: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    fn new(status: u16, mime: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            mime,
            extra: Vec::new(),
            body,
        }
    }
}

/// Replace remote script URLs with a copy the server hosts, so a render never depends on a CDN.
#[derive(Clone, Debug)]
pub struct ScriptSwap {
    /// A remote `http(s)` URL is swapped when its lowercase text contains this (lowercase) text...
    pub url_contains: String,
    /// ...and ends with this (lowercase) text.
    pub url_ends_with: String,
    /// The path the copy is served at, under `/__hf/` (for example `/__hf/gsap.js`).
    pub route: String,
    /// The script bytes the route serves. The caller supplies them (a library's licence is not this
    /// crate's).
    pub body: Arc<str>,
}

impl ScriptSwap {
    /// The GSAP swap: any `gsap.min.js` on any CDN becomes `/__hf/gsap.js`.
    pub fn gsap(body: Arc<str>) -> Self {
        Self {
            url_contains: "gsap".to_string(),
            url_ends_with: "gsap.min.js".to_string(),
            route: "/__hf/gsap.js".to_string(),
            body,
        }
    }
}

/// The app's page policy: the runtime injected into the entry page and the script swaps applied to
/// every served HTML page.
#[derive(Clone, Debug, Default)]
pub struct Injection {
    /// Script source served at `/__hf/runtime.js` and referenced first in the entry page's `<head>`.
    /// `None` injects nothing and serves no runtime.
    pub runtime: Option<Arc<str>>,
    /// Remote script URLs to replace with hosted copies.
    pub swaps: Vec<ScriptSwap>,
}

impl Injection {
    /// Motion's deterministic runtime ([`RUNTIME_JS`]) and, when given, the GSAP swap.
    pub fn deterministic(gsap_js: Option<Arc<str>>) -> Self {
        Self {
            runtime: Some(Arc::from(RUNTIME_JS)),
            swaps: gsap_js.map(ScriptSwap::gsap).into_iter().collect(),
        }
    }

    fn validate(&self) -> std::io::Result<()> {
        for swap in &self.swaps {
            if !swap.route.starts_with("/__hf/") || swap.route == "/__hf/runtime.js" {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "script swap route `{}` must be a /__hf/ path other than runtime.js",
                        swap.route
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// What the router needs to answer: the project, its entry page and the app's page policy.
pub struct Project {
    /// The project folder.
    pub dir: PathBuf,
    /// The entry page, relative to `dir`.
    pub entry: String,
    /// The runtime and script swaps (see [`Injection`]).
    pub injection: Injection,
}

/// A running project host: where to point the browser, what the page logged, and how to stop it.
pub struct Handle {
    /// The entry page's URL, `http://127.0.0.1:<port>/<entry>`.
    pub url: String,
    server: ProjectServer,
}

impl Handle {
    /// The loopback port.
    pub fn port(&self) -> u16 {
        self.server.port()
    }

    /// Page `console`-style log lines the runtime posted (capped).
    pub fn logs(&self) -> Vec<String> {
        self.server.logs()
    }

    /// Stop accepting connections and join the accept thread. Also done on drop.
    pub fn shutdown(&mut self) {
        self.server.shutdown();
    }
}

/// Bind 127.0.0.1 on a free port and serve `dir` with `entry` as the entry page under the app's
/// [`Injection`] policy.
pub fn serve(dir: PathBuf, entry: String, injection: Injection) -> std::io::Result<Handle> {
    let server = ProjectServer::start_with(dir, entry, injection)?;
    let url = server.url(&server.entry());
    Ok(Handle { url, server })
}

pub struct ProjectServer {
    entry: String,
    port: u16,
    stop: Arc<AtomicBool>,
    logs: Arc<Mutex<Vec<String>>>,
    accept: Option<std::thread::JoinHandle<()>>,
}

impl ProjectServer {
    /// Bind 127.0.0.1 on a free port and serve `dir` with `entry` as the entry page; `gsap_js`
    /// is the GSAP build to serve in place of remote GSAP URLs (see [`Injection::deterministic`]).
    pub fn start(dir: PathBuf, entry: String, gsap_js: Option<Arc<str>>) -> std::io::Result<Self> {
        Self::start_with(dir, entry, Injection::deterministic(gsap_js))
    }

    /// Like [`ProjectServer::start`], with the app's own [`Injection`] policy.
    pub fn start_with(dir: PathBuf, entry: String, injection: Injection) -> std::io::Result<Self> {
        injection.validate()?;
        let entry_name = entry.clone();
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let logs = Arc::new(Mutex::new(Vec::new()));
        let project = Arc::new(Project {
            dir,
            entry,
            injection,
        });
        let accept = {
            let (stop, logs) = (Arc::clone(&stop), Arc::clone(&logs));
            std::thread::Builder::new()
                .name("rightkit-motion-http".to_string())
                .spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let (project, logs) = (Arc::clone(&project), Arc::clone(&logs));
                                let _ = std::thread::Builder::new()
                                    .name("rightkit-motion-conn".to_string())
                                    .spawn(move || serve_connection(stream, port, &project, &logs));
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            Err(_) => std::thread::sleep(Duration::from_millis(50)),
                        }
                    }
                })?
        };
        Ok(Self {
            entry: entry_name,
            port,
            stop,
            logs,
            accept: Some(accept),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The entry page this server was started with, relative to the project folder.
    pub fn entry(&self) -> String {
        self.entry.clone()
    }

    pub fn url(&self, entry: &str) -> String {
        format!(
            "http://127.0.0.1:{}/{}",
            self.port,
            entry.trim_start_matches('/')
        )
    }

    /// Page `console`-style log lines the runtime posted (capped).
    pub fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().clone()
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ProjectServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve_connection(
    mut stream: TcpStream,
    port: u16,
    project: &Project,
    logs: &Mutex<Vec<String>>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    // One request per connection (`Connection: close`): Chrome opens as many as it needs.
    let Some((head, mut body)) = read_head(&mut stream) else {
        return;
    };
    let head_text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head_text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or("/"));
    let (mut host, mut range, mut length) = (None, None, 0usize);
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "host" => host = Some(value.to_string()),
                "range" => range = Some(value.to_string()),
                "content-length" => length = value.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    while body.len() < length.min(MAX_BODY) {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    let reply = if !host_is_ours(host.as_deref(), port) {
        Reply::new(421, "text/plain", b"wrong host".to_vec())
    } else {
        route(project, method, target, range.as_deref(), &body, logs)
    };
    write_reply(&mut stream, method, &reply);
    let _ = stream.shutdown(Shutdown::Both);
}

/// The request head (up to the blank line) and any body bytes already read after it.
fn read_head(stream: &mut TcpStream) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(at + 4);
            buf.truncate(at);
            return Some((buf, rest));
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

pub fn host_is_ours(host: Option<&str>, port: u16) -> bool {
    host.is_some_and(|h| h.eq_ignore_ascii_case(&format!("127.0.0.1:{port}")))
}

fn write_reply(stream: &mut TcpStream, method: &str, reply: &Reply) {
    let reason = match reply.status {
        200 => "OK",
        206 => "Partial Content",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        421 => "Misdirected Request",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        reply.status,
        reply.mime,
        reply.body.len()
    );
    for (name, value) in &reply.extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    if method != "HEAD" {
        let _ = stream.write_all(&reply.body);
    }
    let _ = stream.flush();
}

/// Answer one request. Pure apart from reading project files and appending to `logs`.
pub fn route(
    project: &Project,
    method: &str,
    target: &str,
    range: Option<&str>,
    body: &[u8],
    logs: &Mutex<Vec<String>>,
) -> Reply {
    let (raw_path, _query) = target.split_once('?').unwrap_or((target, ""));
    let path = rightkit_http::percent_decode_component(raw_path);
    if let Some(op) = path.strip_prefix("/__hf/") {
        return match op {
            "runtime.js" => match &project.injection.runtime {
                Some(runtime) => Reply::new(200, "text/javascript", runtime.as_bytes().to_vec()),
                None => Reply::new(404, "text/plain", Vec::new()),
            },
            "log" | "loaded" | "ready" => {
                if op == "log" {
                    let mut logs = logs.lock().unwrap();
                    if logs.len() < MAX_LOGS {
                        logs.push(String::from_utf8_lossy(body).chars().take(400).collect());
                    }
                }
                Reply::new(200, "text/plain", Vec::new())
            }
            _ => match project
                .injection
                .swaps
                .iter()
                .find(|swap| swap.route == path)
            {
                Some(swap) => Reply::new(200, "text/javascript", swap.body.as_bytes().to_vec()),
                None => Reply::new(404, "text/plain", Vec::new()),
            },
        };
    }
    if method != "GET" && method != "HEAD" {
        return Reply::new(405, "text/plain", Vec::new());
    }
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() {
        project.entry.as_str()
    } else {
        rel
    };
    let Some(file) = resolve_inside(&project.dir, rel) else {
        return Reply::new(403, "text/plain", b"outside project".to_vec());
    };
    // A link inside the project must not lead out of it.
    match (file.canonicalize(), project.dir.canonicalize()) {
        (Ok(real), Ok(root)) if !real.starts_with(&root) => {
            return Reply::new(403, "text/plain", b"outside project".to_vec());
        }
        _ => {}
    }
    let Ok(mut bytes) = std::fs::read(&file) else {
        return Reply::new(404, "text/plain", Vec::new());
    };
    let mime = mime_for(&file);
    if mime == "text/html" {
        let text = String::from_utf8_lossy(&bytes);
        let mut html = if project.injection.swaps.is_empty() {
            text.into_owned()
        } else {
            swap_scripts(&text, &project.injection.swaps)
        };
        if rel == project.entry && project.injection.runtime.is_some() {
            html = inject_runtime(&html);
        }
        return Reply::new(200, mime, html.into_bytes());
    }
    // Media needs byte ranges for seeking.
    let mut reply = Reply::new(200, mime, Vec::new());
    reply.extra.push(("Accept-Ranges", "bytes".to_string()));
    if let Some((a, b)) = range.and_then(|r| parse_range(r, bytes.len())) {
        let total = bytes.len();
        let mut slice = bytes.split_off(a);
        slice.truncate(b - a + 1);
        reply.status = 206;
        reply
            .extra
            .push(("Content-Range", format!("bytes {a}-{b}/{total}")));
        reply.body = slice;
    } else {
        reply.body = bytes;
    }
    reply
}

pub fn resolve_inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return None;
    }
    Some(root.join(p))
}

fn parse_range(value: &str, len: usize) -> Option<(usize, usize)> {
    let spec = value.strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    if len == 0 {
        return None;
    }
    let (start, end) = if a.is_empty() {
        let n: usize = b.parse().ok()?;
        (len.saturating_sub(n), len - 1)
    } else {
        (
            a.parse().ok()?,
            if b.is_empty() {
                len - 1
            } else {
                b.parse().ok()?
            },
        )
    };
    (start <= end && start < len).then(|| (start, end.min(len - 1)))
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html",
        Some("js") | Some("mjs") => "text/javascript",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        _ => "application/octet-stream",
    }
}

/// Replace remote GSAP URLs (any version on any CDN) with the served copy (`/__hf/gsap.js`).
pub fn swap_gsap_cdn(html: &str) -> String {
    swap_scripts(html, &[ScriptSwap::gsap(Arc::from(""))])
}

/// Replace every remote `http(s)` URL that matches a [`ScriptSwap`] with that swap's route.
pub fn swap_scripts(html: &str, swaps: &[ScriptSwap]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let Some(pos) = rest.find("http") else {
            out.push_str(rest);
            break;
        };
        let tail = &rest[pos..];
        if !(tail.starts_with("https://") || tail.starts_with("http://")) {
            out.push_str(&rest[..pos + 4]);
            rest = &rest[pos + 4..];
            continue;
        }
        let end = tail.find(['"', '\'', ' ', '>']).unwrap_or(tail.len());
        let url = &tail[..end];
        let lower = url.to_ascii_lowercase();
        out.push_str(&rest[..pos]);
        match swaps
            .iter()
            .find(|swap| lower.contains(&swap.url_contains) && lower.ends_with(&swap.url_ends_with))
        {
            Some(swap) => out.push_str(&swap.route),
            None => out.push_str(url),
        }
        rest = &tail[end..];
    }
    out
}

pub fn inject_runtime(html: &str) -> String {
    let tag = "<script src=\"/__hf/runtime.js\"></script>";
    let lower = html.to_ascii_lowercase();
    if let Some(p) = lower.find("<head") {
        if let Some(gt) = lower[p..].find('>') {
            let at = p + gt + 1;
            return format!("{}{}{}", &html[..at], tag, &html[at..]);
        }
    }
    format!("{tag}{html}")
}
#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (PathBuf, Project) {
        let dir = std::env::temp_dir().join(format!(
            "rk-motion-srv-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("index.html"),
            "<html><head><script src=\"https://cdn.example.com/gsap/3.12.5/gsap.min.js\"></script></head><body></body></html>",
        )
        .unwrap();
        std::fs::write(dir.join("clip.mp4"), b"0123456789").unwrap();
        (
            dir.clone(),
            Project {
                dir,
                entry: "index.html".into(),
                injection: Injection::deterministic(Some(Arc::from(
                    "/* gsap stand-in */ ".repeat(600).as_str(),
                ))),
            },
        )
    }

    fn get(p: &Project, target: &str, range: Option<&str>) -> Reply {
        route(p, "GET", target, range, &[], &Mutex::new(Vec::new()))
    }

    #[test]
    fn entry_gets_the_runtime_and_the_bundled_gsap() {
        let (dir, p) = project();
        let r = get(&p, "/index.html?x=1", None);
        let html = String::from_utf8(r.body).unwrap();
        assert_eq!(r.status, 200);
        assert!(html.contains("<head><script src=\"/__hf/runtime.js\"></script>"));
        assert!(html.contains("src=\"/__hf/gsap.js\""));
        assert!(!html.contains("cdn.example.com"));
        assert_eq!(get(&p, "/", None).status, 200, "the root path is the entry");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_runtime_publishes_its_metadata_for_the_engine() {
        let (dir, p) = project();
        let js = String::from_utf8(get(&p, "/__hf/runtime.js", None).body).unwrap();
        assert!(js.contains("window.__hf_seek") && js.contains("window.__hf_meta"));
        assert!(get(&p, "/__hf/gsap.js", None).body.len() > 10_000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paths_outside_the_project_are_refused() {
        let (dir, p) = project();
        assert_eq!(get(&p, "/../secret.txt", None).status, 403);
        assert_eq!(get(&p, "/%2e%2e/secret.txt", None).status, 403);
        assert_eq!(get(&p, "/missing.png", None).status, 404);
        assert_eq!(
            route(
                &p,
                "POST",
                "/index.html",
                None,
                &[],
                &Mutex::new(Vec::new())
            )
            .status,
            405
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn media_serves_byte_ranges() {
        let (dir, p) = project();
        let r = get(&p, "/clip.mp4", Some("bytes=2-5"));
        assert_eq!((r.status, r.body.as_slice()), (206, &b"2345"[..]));
        assert!(r
            .extra
            .iter()
            .any(|(k, v)| *k == "Content-Range" && v == "bytes 2-5/10"));
        assert_eq!(get(&p, "/clip.mp4", None).body.len(), 10);
        assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(parse_range("bytes=20-", 10), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn log_posts_are_kept_and_capped() {
        let (dir, p) = project();
        let logs = Mutex::new(Vec::new());
        for _ in 0..(MAX_LOGS + 5) {
            route(&p, "POST", "/__hf/log", None, b"{\"text\":\"boom\"}", &logs);
        }
        assert_eq!(logs.lock().unwrap().len(), MAX_LOGS);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_servers_own_origin_is_answered() {
        assert!(host_is_ours(Some("127.0.0.1:4000"), 4000));
        assert!(!host_is_ours(Some("localhost:4000"), 4000));
        assert!(!host_is_ours(Some("127.0.0.1:4001"), 4000));
        assert!(!host_is_ours(None, 4000));
    }

    #[test]
    fn a_real_socket_round_trip_serves_the_entry() {
        let (dir, _) = project();
        let mut server = ProjectServer::start(dir.clone(), "index.html".into(), None).unwrap();
        let port = server.port();
        let ask = |host: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(format!("GET /index.html HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
                .unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        assert!(ask(&format!("127.0.0.1:{port}")).starts_with("HTTP/1.1 200"));
        assert!(ask("evil.example:80").starts_with("HTTP/1.1 421"));
        server.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }
}
