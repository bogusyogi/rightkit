//! Site-root serving: a second custom scheme (`<app>-site://`) that serves allowlisted
//! subresources beneath a granted site root.
//!
//! Mechanism: host `site_root.rs` (root inference, MIME allowlist, containment checked after
//! canonicalization, opaque per-grant tokens) and `stream_http.rs`.
//!
//! Flow: the app grants a document it already holds through the broker (the
//! `rk_shell_site_grant` command, or [`grant_document_site`]). The shell infers a site root (the
//! nearest enclosing project marker, never a filesystem root or the home directory, falling back to
//! the document's own folder), mints an opaque token and returns `<scheme>://localhost/<token>/`.
//! A document whose `<base href>` points there resolves `src`, CSS `url()`, fonts and scripts
//! natively.
//!
//! Security model:
//! * Tokens are opaque and per grant. [`PathBroker::revoke_site_root`] ends one permanently.
//! * A request is percent-decoded, refused when it carries `..`, a root or a prefix component,
//!   canonicalized, and re-checked against the canonical root, so a symlink that leaves the tree
//!   fails after resolution.
//! * Denied file names (by default the dotenv family and the npm and netrc credential files;
//!   configurable on [`SitePolicy`]) are refused as requested and again after symlink resolution.
//! * Only the MIME allowlist ([`site_mime`]) is served, with `nosniff` on every body. Page script
//!   gets no `fetch()` access to this scheme (the app's CSP decides that).
//! * A site root authorises this protocol only. It is not a file grant: the document commands
//!   still refuse any file the person did not hand to the app.

use std::path::{Component, Path, PathBuf};

use tauri::http::{header, Method, Request, Response, StatusCode};

use crate::broker::{links_stay_in, normalize_existing_file, path_to_string, PathBroker};
use crate::error::ShellError;
use crate::stream::{cors, empty, finish, method_gate_status, parse_range, ranged, read_range};

/// Directory names that mark a plausible project root when walking up from a document.
pub const ROOT_MARKERS: [&str; 3] = [".git", ".hg", ".svn"];

/// File names that mark a plausible project root when walking up from a document.
pub const ROOT_MARKER_FILES: [&str; 5] = [
    "package.json",
    "pnpm-workspace.yaml",
    "Cargo.toml",
    "go.mod",
    "pyproject.toml",
];

/// How many directory levels above the document are considered. Bounds both the stat cost of
/// inference and how far a single grant can reach.
pub const MAX_ROOT_DEPTH: usize = 12;

/// Policy for site serving: which names are refused and which extra markers mark a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitePolicy {
    /// File names refused regardless of extension. Each entry is an exact name, or a prefix ending
    /// in `*`. Matching is case-insensitive against the final path component.
    pub denied_names: Vec<String>,
    /// Extra file or directory names (beside the built-in project markers) that mark a site root.
    pub root_markers: Vec<String>,
}

impl Default for SitePolicy {
    fn default() -> Self {
        // Credential and environment files a page must never be able to read back.
        let denied = [
            ".env".to_owned(),
            ".env.*".to_owned(),
            ".npmrc".to_owned(),
            ".netrc".to_owned(),
        ];
        Self {
            denied_names: denied.to_vec(),
            root_markers: Vec::new(),
        }
    }
}

impl SitePolicy {
    /// Refuse one more file name (exact, or a prefix ending in `*`).
    pub fn deny(mut self, name: &str) -> Self {
        self.denied_names.push(name.to_owned());
        self
    }

    /// Treat one more name as a root marker.
    pub fn marker(mut self, name: &str) -> Self {
        self.root_markers.push(name.to_owned());
        self
    }

    /// True when `name` is refused by the denied-name list.
    pub fn is_denied(&self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        self.denied_names.iter().any(|pattern| {
            let pattern = pattern.to_ascii_lowercase();
            match pattern.strip_suffix('*') {
                Some(prefix) => lower.starts_with(prefix),
                None => lower == pattern,
            }
        })
    }
}

/// MIME allowlist for site subresources. Deliberately narrow: an extension absent from this table
/// is refused (415) rather than served as `application/octet-stream`.
pub fn site_mime(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "css" => "text/css",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "apng" => "image/apng",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "webm" => "video/webm",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "vtt" => "text/vtt",
        "srt" => "application/x-subrip",
        "js" | "mjs" | "cjs" => "text/javascript",
        "json" => "application/json",
        "map" => "application/json",
        "wasm" => "application/wasm",
        _ => return None,
    })
}

/// The user's home directory, used only to refuse it as a site root.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// True when `dir` is too broad to ever be a site root: a filesystem root, a bare volume root, or
/// the user's home directory.
fn is_too_broad(dir: &Path) -> bool {
    if dir.parent().is_none() {
        return true;
    }
    let depth = dir
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if depth == 0 {
        return true;
    }
    home_dir().is_some_and(|home| {
        std::fs::canonicalize(&home).is_ok_and(|home| home == dir) || home == dir
    })
}

fn has_root_marker(dir: &Path, policy: &SitePolicy) -> bool {
    // A marker may be a link; one that leads to another computer is not looked at.
    let marker = |name: &str| Some(dir.join(name)).filter(|path| links_stay_in(dir, path));
    ROOT_MARKERS
        .iter()
        .copied()
        .chain(policy.root_markers.iter().map(String::as_str))
        .any(|m| marker(m).is_some_and(|path| path.exists()))
        || ROOT_MARKER_FILES
            .iter()
            .any(|m| marker(m).is_some_and(|path| path.is_file()))
}

/// Infer the site root for a document: the nearest enclosing directory with a project marker,
/// searching upward at most [`MAX_ROOT_DEPTH`] levels and never returning a directory
/// `is_too_broad` rejects. Falls back to the document's own directory (the pre-existing
/// behaviour), so a loose HTML file grants no more than before.
pub fn infer_site_root(doc_path: &Path, policy: &SitePolicy) -> Option<PathBuf> {
    infer_site_root_report(doc_path, policy).map(|found| found.root)
}

/// The result of [`infer_site_root_report`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredSiteRoot {
    /// The inferred root (canonical).
    pub root: PathBuf,
    /// True when `root` is a directory that carries a project marker; false when inference found
    /// none and fell back to the document's own folder.
    pub marker_found: bool,
}

/// Like [`infer_site_root`], and also reports whether a project marker was found, so an app can
/// ask the person to confirm a fallback folder (see [`validate_chosen_site_root`]).
pub fn infer_site_root_report(doc_path: &Path, policy: &SitePolicy) -> Option<InferredSiteRoot> {
    let doc_dir = std::fs::canonicalize(doc_path.parent()?).ok()?;
    let mut candidate = doc_dir.as_path();
    for _ in 0..MAX_ROOT_DEPTH {
        if is_too_broad(candidate) {
            break;
        }
        if has_root_marker(candidate, policy) {
            return Some(InferredSiteRoot {
                root: candidate.to_path_buf(),
                marker_found: true,
            });
        }
        match candidate.parent() {
            Some(parent) => candidate = parent,
            None => break,
        }
    }
    Some(InferredSiteRoot {
        root: doc_dir,
        marker_found: false,
    })
}

/// Validate a directory the person chose as a site root (for example from a folder dialog):
/// it must exist, be a directory, and not be too broad (a filesystem or volume root, or the home
/// directory). Returns the canonical path. This is the check the shell applies to a root it
/// accepts; apps call it before [`PathBroker::grant_site_root`].
pub fn validate_chosen_site_root(dir: &Path) -> Result<PathBuf, ShellError> {
    let canonical = std::fs::canonicalize(dir)?;
    if !canonical.is_dir() {
        return Err(ShellError::Invalid("site root is not a directory".into()));
    }
    if is_too_broad(&canonical) {
        return Err(ShellError::BrokerDenied(
            "site root is too broad (a filesystem root or the home directory)".into(),
        ));
    }
    Ok(canonical)
}

/// Split a request path `/<token>/<relative path>` into `(token, percent-decoded relative path)`.
pub fn split_site_request(uri_path: &str) -> Option<(String, String)> {
    let trimmed = uri_path.trim_start_matches('/');
    let (token, rest) = trimmed.split_once('/')?;
    if token.is_empty() || rest.is_empty() {
        return None;
    }
    Some((token.to_string(), percent_decode(rest)))
}

/// Minimal percent-decoder for URL paths. An invalid escape passes through literally, so a file
/// whose name contains a bare `%` still resolves.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolve `rel` beneath `root`. Refuses `..`, root and prefix components and denied names up
/// front, then canonicalizes and re-checks containment and the denied name on the real target, so
/// a symlink pointing outside the tree (or at a denied file) fails.
pub fn resolve_in_root(root: &Path, rel: &str, policy: &SitePolicy) -> Result<PathBuf, ShellError> {
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() {
        return Err(ShellError::FileNotFound("empty asset path".into()));
    }
    if rel.contains('\0') {
        return Err(ShellError::Invalid("path contains a NUL byte".into()));
    }
    let requested = Path::new(rel);
    let escapes = requested.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::Prefix(_) | Component::RootDir
        )
    });
    if escapes {
        return Err(ShellError::BrokerDenied(
            "asset is outside the granted site root".into(),
        ));
    }
    if requested
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| policy.is_denied(n))
    {
        return Err(ShellError::BrokerDenied("asset type is not allowed".into()));
    }
    contained(root, &root.join(requested), policy)
}

/// Canonicalize `path` and require the real target to be under the real `root` and not denied. A
/// link to another computer is refused by its text: following it would already contact that computer.
fn contained(root: &Path, path: &Path, policy: &SitePolicy) -> Result<PathBuf, ShellError> {
    let root = std::fs::canonicalize(root)?;
    if !links_stay_in(&root, path) {
        return Err(ShellError::BrokerDenied(
            "asset is outside the granted site root".into(),
        ));
    }
    let target = std::fs::canonicalize(path)?;
    if !target.starts_with(&root) {
        return Err(ShellError::BrokerDenied(
            "asset is outside the granted site root".into(),
        ));
    }
    if target
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| policy.is_denied(n))
    {
        return Err(ShellError::BrokerDenied("asset type is not allowed".into()));
    }
    Ok(target)
}

fn escapes_root() -> ShellError {
    ShellError::BrokerDenied("asset path escapes the granted site root".into())
}

/// Resolve a reference written in a document: `rel` is relative to the document's folder
/// `base_dir`, which must lie inside `root`. Unlike [`resolve_in_root`], `..` is accepted: it is
/// folded lexically against `root` (never above it), as a browser does, and the folded path then
/// goes through [`resolve_in_root`]. `rel` is taken literally, with no percent-decoding.
pub fn resolve_relative_in_root(
    root: &Path,
    base_dir: &Path,
    rel: &str,
    policy: &SitePolicy,
) -> Result<PathBuf, ShellError> {
    let root = std::fs::canonicalize(root)?;
    let base = std::fs::canonicalize(base_dir)?;
    let mut parts: Vec<std::ffi::OsString> = base
        .strip_prefix(&root)
        .map_err(|_| escapes_root())?
        .components()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    for component in Path::new(rel).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => parts.push(name.to_os_string()),
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(escapes_root());
                }
            }
            _ => return Err(escapes_root()),
        }
    }
    let relative: PathBuf = if parts.is_empty() {
        PathBuf::from(".")
    } else {
        parts.iter().collect()
    };
    resolve_in_root(&root, &relative.to_string_lossy(), policy)
}

/// [`resolve_relative_in_root`] for a link to another document: a folder resolves to its
/// `index.html` or `index.htm`. The index file is resolved again, so one that is a symlink leaving
/// `root`, or pointing at a denied name, is refused.
pub fn resolve_link_in_root(
    root: &Path,
    base_dir: &Path,
    rel: &str,
    policy: &SitePolicy,
) -> Result<PathBuf, ShellError> {
    let target = resolve_relative_in_root(root, base_dir, rel, policy)?;
    if !target.is_dir() {
        return Ok(target);
    }
    let real_root = std::fs::canonicalize(root)?;
    let index = ["index.html", "index.htm"]
        .iter()
        .map(|name| target.join(name))
        // A link to another computer is not looked at here; `contained` refuses it.
        .find(|candidate| !links_stay_in(&real_root, candidate) || candidate.is_file())
        .ok_or_else(|| ShellError::FileNotFound("linked folder has no index.html".into()))?;
    contained(root, &index, policy)
}

/// Whether a link to the local file `path` may open it: `openable` accepts the path, its name is
/// not denied by `policy`, and it does not carry the `env` extension.
pub fn is_safe_document_link(
    path: &Path,
    policy: &SitePolicy,
    openable: impl Fn(&str) -> bool,
) -> bool {
    if !openable(&path.to_string_lossy()) {
        return false;
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let env_file = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("env"));
    !policy.is_denied(file_name) && !env_file
}

/// Authorize a relative reference from `document` and return `(base_dir, root_dir)`: the
/// document's folder and the directory the reference must stay inside.
///
/// `document` must be a granted file. `root_dir` is, in this order: the directory of the site grant
/// `site_token`; the folder of the granted file `root_path`; the document's folder. The first two
/// must contain the document. `app_name` completes the "not authorized" refusals.
pub fn authorize_relative_document(
    broker: &PathBroker,
    app_name: &str,
    document: &str,
    root_path: Option<&str>,
    site_token: Option<&str>,
) -> Result<(PathBuf, PathBuf), ShellError> {
    let require = |path: &Path, what: &str| -> Result<(), ShellError> {
        if broker.is_granted_normalized(path)? {
            Ok(())
        } else {
            Err(ShellError::BrokerDenied(format!(
                "{what} is not authorized; open it through {app_name} first"
            )))
        }
    };
    let outside =
        || ShellError::BrokerDenied("document is outside the granted site root".to_owned());
    // Both paths come from the page: a network one is judged by its text before the disk is asked.
    broker.refuse_unopened_network(document)?;
    let html = normalize_existing_file(document)?;
    require(&html, "document")?;
    let base_dir = html
        .parent()
        .ok_or_else(|| ShellError::FileNotFound("document has no parent directory".into()))?
        .to_path_buf();
    // A site grant is checked first because it is always at least as wide as `root_path`.
    let root_dir = if let Some(token) = site_token {
        let root = broker.resolve_site_root(token).map_err(|e| match e {
            ShellError::BrokerDenied(_) => {
                ShellError::BrokerDenied("unknown or revoked site root token".into())
            }
            other => other,
        })?;
        if !std::fs::canonicalize(&html)?.starts_with(&root) {
            return Err(outside());
        }
        root
    } else if let Some(root_path) = root_path {
        broker.refuse_unopened_network(root_path)?;
        let root_file = normalize_existing_file(root_path)?;
        require(&root_file, "site root")?;
        let root = std::fs::canonicalize(root_file.parent().ok_or_else(|| {
            ShellError::FileNotFound("site root has no parent directory".into())
        })?)?;
        if !std::fs::canonicalize(&html)?.starts_with(&root) {
            return Err(outside());
        }
        root
    } else {
        base_dir.clone()
    };
    Ok((base_dir, root_dir))
}

/// Validate a site root the person picked for `document`: an existing directory, not too broad,
/// that contains the document, so the choice never covers folders unrelated to the open file.
/// Returns the canonical directory.
pub fn validate_site_root_for_document(dir: &Path, document: &Path) -> Result<PathBuf, ShellError> {
    let chosen = validate_chosen_site_root(dir).map_err(|e| match e {
        ShellError::Invalid(_) => ShellError::Invalid("chosen site root is not a directory".into()),
        ShellError::BrokerDenied(_) => {
            ShellError::BrokerDenied("chosen site root is too broad".into())
        }
        other => other,
    })?;
    if !std::fs::canonicalize(document)?.starts_with(&chosen) {
        return Err(ShellError::BrokerDenied(
            "chosen site root does not contain the document".into(),
        ));
    }
    Ok(chosen)
}

/// A site grant: the opaque token and the directory it serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteGrant {
    pub token: String,
    pub root: PathBuf,
}

/// Grant the site root of a document the person already opened. The document must be a granted
/// file; its root is inferred with `policy`, and the grant covers only this protocol.
pub fn grant_document_site(
    broker: &PathBroker,
    document: &str,
    policy: &SitePolicy,
) -> Result<SiteGrant, ShellError> {
    let granted = broker.require_file(document)?;
    let root = infer_site_root(Path::new(&granted), policy)
        .ok_or_else(|| ShellError::Invalid("document has no parent directory".into()))?;
    let token = broker.grant_site_root(&root)?;
    Ok(SiteGrant {
        token,
        root: PathBuf::from(path_to_string(&root)),
    })
}

/// The base URL a document uses for a site token (`<base href>`), per platform convention.
pub fn site_base_url(scheme: &str, token: &str) -> String {
    if cfg!(windows) {
        format!("http://{scheme}.localhost/{token}/")
    } else {
        format!("{scheme}://localhost/{token}/")
    }
}

fn base_builder(status: StatusCode, mime: &str, len: u64) -> tauri::http::response::Builder {
    ranged(status, mime, len).header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
}

/// Serve one `<scheme>://localhost/<token>/<relative path>` request. Validation (token, containment,
/// denied names, MIME, stat, range) is synchronous; only the body read runs on a worker thread.
/// `respond` runs exactly once.
pub fn serve_site_request<F>(
    broker: &PathBroker,
    policy: &SitePolicy,
    request: &Request<Vec<u8>>,
    respond: F,
) where
    F: FnOnce(Response<Vec<u8>>) + Send + 'static,
{
    if let Some(status) = method_gate_status(request.method()) {
        return respond(empty(status));
    }
    let Some((token, rel)) = split_site_request(request.uri().path()) else {
        return respond(empty(StatusCode::BAD_REQUEST));
    };
    let Ok(root) = broker.resolve_site_root(&token) else {
        return respond(empty(StatusCode::FORBIDDEN));
    };
    let target = match resolve_in_root(&root, &rel, policy) {
        Ok(target) => target,
        // A policy refusal (403) stays distinct from a missing file (404) so the UI never reports
        // a containment failure as "not found".
        Err(ShellError::BrokerDenied(_)) => return respond(empty(StatusCode::FORBIDDEN)),
        Err(ShellError::Invalid(_)) => return respond(empty(StatusCode::BAD_REQUEST)),
        Err(_) => return respond(empty(StatusCode::NOT_FOUND)),
    };
    let Some(mime) = target
        .extension()
        .and_then(|e| e.to_str())
        .and_then(site_mime)
    else {
        return respond(empty(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    };
    let Ok(meta) = std::fs::metadata(&target) else {
        return respond(empty(StatusCode::NOT_FOUND));
    };
    if !meta.is_file() {
        return respond(empty(StatusCode::NOT_FOUND));
    }
    let total = meta.len();
    let is_head = request.method() == Method::HEAD;

    if let Some(range_header) = request.headers().get(header::RANGE) {
        let Some((start, end)) = range_header
            .to_str()
            .ok()
            .and_then(|text| parse_range(text, total))
        else {
            return respond(finish(
                cors(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}")),
                Vec::new(),
            ));
        };
        let content_range = format!("bytes {start}-{end}/{total}");
        if is_head {
            return respond(finish(
                base_builder(StatusCode::PARTIAL_CONTENT, mime, end - start + 1)
                    .header(header::CONTENT_RANGE, content_range),
                Vec::new(),
            ));
        }
        std::thread::spawn(move || {
            let response = match read_range(&target, start, end) {
                Ok(bytes) => finish(
                    base_builder(StatusCode::PARTIAL_CONTENT, mime, end - start + 1)
                        .header(header::CONTENT_RANGE, content_range),
                    bytes,
                ),
                Err(_) => empty(StatusCode::NOT_FOUND),
            };
            respond(response);
        });
        return;
    }

    if is_head {
        return respond(finish(
            base_builder(StatusCode::OK, mime, total),
            Vec::new(),
        ));
    }
    std::thread::spawn(move || {
        let response = match std::fs::read(&target) {
            Ok(bytes) => finish(base_builder(StatusCode::OK, mime, total), bytes),
            Err(_) => empty(StatusCode::NOT_FOUND),
        };
        respond(response);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// `serve_site_request` answers through a callback that may run on a worker thread. The channel
    /// makes each request synchronous for the test and proves it answered exactly once.
    fn site_sync(broker: &PathBroker, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        serve_site_request(broker, &SitePolicy::default(), request, move |response| {
            let _ = tx.send(response);
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("serve_site_request responds exactly once")
    }

    fn site_get(token: &str, rel: &str) -> Request<Vec<u8>> {
        Request::builder()
            .uri(format!("viewright-site://localhost/{token}/{rel}"))
            .body(Vec::new())
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_pointing_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("site");
        std::fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, b"x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link.png")).unwrap();

        let err = resolve_in_root(&root, "link.png", &SitePolicy::default()).unwrap_err();
        assert_eq!(err.code(), "broker_denied", "unexpected error: {err}");

        // Through the scheme the same escape is a policy refusal, not a 404.
        let broker = PathBroker::default();
        let token = broker.grant_site_root(&root).unwrap();
        assert_eq!(
            site_sync(&broker, &site_get(&token, "link.png")).status(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn revoked_root_stops_serving_immediately() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.png"), b"x").unwrap();
        let broker = PathBroker::default();
        let token = broker.grant_site_root(dir.path()).unwrap();
        assert_eq!(
            site_sync(&broker, &site_get(&token, "a.png")).status(),
            StatusCode::OK
        );

        broker.revoke_site_root(&token).unwrap();

        assert_eq!(
            site_sync(&broker, &site_get(&token, "a.png")).status(),
            StatusCode::FORBIDDEN
        );
    }
}

#[cfg(test)]
mod restored_tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::broker::PathBroker;
    use tauri::http::{header, Request, Response, StatusCode};

    const SCHEME: &str = "demo-site";

    fn write(root: &Path, rel: &str, body: &[u8]) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, body).unwrap();
    }

    fn serve(
        broker: &PathBroker,
        policy: &SitePolicy,
        token: &str,
        rel: &str,
    ) -> Response<Vec<u8>> {
        let request = Request::builder()
            .uri(format!("{SCHEME}://localhost/{token}/{rel}"))
            .body(Vec::new())
            .unwrap();
        let (tx, rx) = mpsc::channel();
        serve_site_request(broker, policy, &request, move |response| {
            let _ = tx.send(response);
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("serve_site_request responds exactly once")
    }

    /// A granted root holding the given files, plus its token.
    fn granted_root(files: &[(&str, &[u8])]) -> (tempfile::TempDir, PathBroker, String) {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in files {
            write(dir.path(), rel, body);
        }
        let broker = PathBroker::default();
        let token = broker.grant_site_root(dir.path()).unwrap();
        (dir, broker, token)
    }

    #[test]
    fn denied_names_are_refused_by_default_whatever_their_case() {
        let (_dir, broker, token) = granted_root(&[
            (".env", b"SECRET=1"),
            (".env.local", b"SECRET=2"),
            (".npmrc", b"//registry:_authToken=x"),
            (".netrc", b"machine x"),
            (".ENV.Production", b"SECRET=3"),
            ("ok.css", b"body{}"),
        ]);
        let policy = SitePolicy::default();
        for denied in [".env", ".env.local", ".npmrc", ".netrc", ".ENV.Production"] {
            assert_eq!(
                serve(&broker, &policy, &token, denied).status(),
                StatusCode::FORBIDDEN,
                "{denied} must be refused"
            );
        }
        assert_eq!(
            serve(&broker, &policy, &token, "ok.css").status(),
            StatusCode::OK
        );
    }

    #[test]
    fn denied_names_are_configurable() {
        let (_dir, broker, token) = granted_root(&[
            ("secret.css", b"a{}"),
            ("secrets-notes.css", b"b{}"),
            ("other.css", b"c{}"),
        ]);
        let policy = SitePolicy::default().deny("secret*");
        assert_eq!(
            serve(&broker, &policy, &token, "secret.css").status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            serve(&broker, &policy, &token, "secrets-notes.css").status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            serve(&broker, &policy, &token, "other.css").status(),
            StatusCode::OK
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_and_symlink_to_a_denied_file_are_refused() {
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("outside.css");
        std::fs::write(&outside_file, b"x{}").unwrap();
        let (dir, broker, token) = granted_root(&[(".env", b"SECRET=1"), ("ok.css", b"a{}")]);
        std::os::unix::fs::symlink(&outside_file, dir.path().join("escape.css")).unwrap();
        std::os::unix::fs::symlink(dir.path().join(".env"), dir.path().join("alias.css")).unwrap();
        let policy = SitePolicy::default();

        assert_eq!(
            serve(&broker, &policy, &token, "escape.css").status(),
            StatusCode::FORBIDDEN
        );
        // The requested name looks harmless; the resolved target is a denied file.
        assert_eq!(
            serve(&broker, &policy, &token, "alias.css").status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            serve(&broker, &policy, &token, "ok.css").status(),
            StatusCode::OK
        );
    }

    #[test]
    fn traversal_is_refused_even_when_percent_encoded() {
        let (_dir, broker, token) = granted_root(&[("ok.css", b"a{}")]);
        let policy = SitePolicy::default();
        assert_eq!(
            serve(&broker, &policy, &token, "../ok.css").status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            serve(&broker, &policy, &token, "..%2Fok.css").status(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn percent_decoding_resolves_spaces_and_unicode_and_passes_bad_escapes_through() {
        let (_dir, broker, token) = granted_root(&[
            ("my photo.png", b"png"),
            ("100%zz.css", b"a{}"),
            ("caf\u{e9}.css", b"b{}"),
        ]);
        let policy = SitePolicy::default();
        assert_eq!(
            serve(&broker, &policy, &token, "my%20photo.png").status(),
            StatusCode::OK
        );
        assert_eq!(
            serve(&broker, &policy, &token, "100%zz.css").status(),
            StatusCode::OK
        );
        assert_eq!(
            serve(&broker, &policy, &token, "caf%C3%A9.css").status(),
            StatusCode::OK
        );

        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%E2%9C%93"), "\u{2713}");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(
            split_site_request("/tok/a%2Fb.css"),
            Some(("tok".into(), "a/b.css".into()))
        );
        assert_eq!(split_site_request("/tok/"), None);
        assert_eq!(split_site_request("/tok"), None);
    }

    #[test]
    fn only_allowlisted_mime_types_are_served_with_nosniff() {
        let (_dir, broker, token) = granted_root(&[
            ("page.html", b"<p>x</p>"),
            ("tool.exe", b"MZ"),
            ("icon.svg", b"<svg/>"),
            ("app.js", b"void 0;"),
            ("favicon.ico", b"\0\0"),
        ]);
        let policy = SitePolicy::default();

        // Documents and unknown types are never served as sub-resources.
        assert_eq!(
            serve(&broker, &policy, &token, "page.html").status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            serve(&broker, &policy, &token, "tool.exe").status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );

        let svg = serve(&broker, &policy, &token, "icon.svg");
        assert_eq!(svg.status(), StatusCode::OK);
        assert_eq!(svg.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(svg.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

        let js = serve(&broker, &policy, &token, "app.js");
        assert_eq!(js.headers()[header::CONTENT_TYPE], "text/javascript");

        let ico = serve(&broker, &policy, &token, "favicon.ico");
        assert_eq!(ico.headers()[header::CONTENT_TYPE], "image/x-icon");

        assert_eq!(site_mime("HTML"), None);
        assert_eq!(site_mime("woff2"), Some("font/woff2"));
    }

    #[test]
    fn ranged_reads_return_partial_content() {
        let (_dir, broker, token) = granted_root(&[("clip.mp4", b"0123456789")]);
        let request = Request::builder()
            .uri(format!("{SCHEME}://localhost/{token}/clip.mp4"))
            .header(header::RANGE, "bytes=2-4")
            .body(Vec::new())
            .unwrap();
        let (tx, rx) = mpsc::channel();
        serve_site_request(&broker, &SitePolicy::default(), &request, move |r| {
            let _ = tx.send(r);
        });
        let response = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.body(), b"234");
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
    }

    #[test]
    fn root_is_inferred_from_a_project_marker_above_the_document() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        write(&project, "package.json", b"{}");
        write(&project, "docs/deep/page.html", b"<p/>");
        let page = project.join("docs/deep/page.html");

        let root = infer_site_root(&page, &SitePolicy::default()).unwrap();
        assert_eq!(root, std::fs::canonicalize(&project).unwrap());

        // A git directory is a marker too.
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        write(&repo, "index.html", b"<p/>");
        assert_eq!(
            infer_site_root(&repo.join("index.html"), &SitePolicy::default()).unwrap(),
            std::fs::canonicalize(&repo).unwrap()
        );

        // An app-declared marker counts when the policy names it.
        let custom = dir.path().join("custom");
        write(&custom, ".site-root", b"");
        write(&custom, "p.html", b"<p/>");
        let policy = SitePolicy::default().marker(".site-root");
        assert_eq!(
            infer_site_root(&custom.join("p.html"), &policy).unwrap(),
            std::fs::canonicalize(&custom).unwrap()
        );
    }

    #[test]
    fn a_document_without_markers_falls_back_to_its_own_folder() {
        let dir = tempfile::tempdir().unwrap();
        let loose = dir.path().join("loose");
        write(&loose, "page.html", b"<p/>");
        assert_eq!(
            infer_site_root(&loose.join("page.html"), &SitePolicy::default()).unwrap(),
            std::fs::canonicalize(&loose).unwrap()
        );
    }

    #[test]
    fn a_document_grant_needs_a_granted_document_and_covers_its_site() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("proj");
        write(&project, "package.json", b"{}");
        write(&project, "style.css", b"a{}");
        write(&project, "index.html", b"<p/>");
        let broker = PathBroker::default();
        let policy = SitePolicy::default();

        let ungranted = project.join("index.html");
        assert!(grant_document_site(&broker, ungranted.to_str().unwrap(), &policy).is_err());

        let granted = broker.grant_file(&ungranted).unwrap();
        let grant = grant_document_site(&broker, &granted, &policy).unwrap();
        assert_eq!(
            broker.resolve_site_root(&grant.token).unwrap(),
            std::fs::canonicalize(&project).unwrap()
        );
        assert_eq!(
            serve(&broker, &policy, &grant.token, "style.css").status(),
            StatusCode::OK
        );
        assert_eq!(
            site_base_url(SCHEME, &grant.token),
            if cfg!(windows) {
                format!("http://{SCHEME}.localhost/{}/", grant.token)
            } else {
                format!("{SCHEME}://localhost/{}/", grant.token)
            }
        );
    }

    #[test]
    fn a_chosen_site_root_must_be_a_real_narrow_directory() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("site");
        std::fs::create_dir_all(&ok).unwrap();
        assert_eq!(
            validate_chosen_site_root(&ok).unwrap(),
            std::fs::canonicalize(&ok).unwrap()
        );
        write(dir.path(), "file.txt", b"x");
        assert!(validate_chosen_site_root(&dir.path().join("file.txt")).is_err());
        assert!(validate_chosen_site_root(&dir.path().join("missing")).is_err());
        let root = std::fs::canonicalize(dir.path())
            .unwrap()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();
        assert!(validate_chosen_site_root(&root).is_err());
    }
}

#[cfg(test)]
mod resolution_tests {
    use super::*;
    use crate::broker::PathBroker;

    struct Tree {
        _dir: tempfile::TempDir,
        /// `<tmp>/site`, canonical.
        root: PathBuf,
        /// `<tmp>/site/pages`
        pages: PathBuf,
        /// `<tmp>`, the parent of the root.
        outside: PathBuf,
    }

    fn tree() -> Tree {
        let dir = tempfile::tempdir().unwrap();
        let outside = std::fs::canonicalize(dir.path()).unwrap();
        let root = outside.join("site");
        let pages = root.join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        for file in [
            "site/pages/a.html",
            "site/style.css",
            "site/.env.md",
            "site/.gitignore",
            "secret.html",
        ] {
            std::fs::write(outside.join(file), "x").unwrap();
        }
        Tree {
            _dir: dir,
            root,
            pages,
            outside,
        }
    }

    fn text(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    fn rel(t: &Tree, rel: &str) -> Result<PathBuf, ShellError> {
        resolve_relative_in_root(&t.root, &t.pages, rel, &SitePolicy::default())
    }

    fn denied(result: Result<PathBuf, ShellError>) {
        assert!(
            matches!(result, Err(ShellError::BrokerDenied(_))),
            "{result:?}"
        );
    }

    #[test]
    fn parent_components_fold_inside_the_root() {
        let t = tree();
        assert_eq!(rel(&t, "../style.css").unwrap(), t.root.join("style.css"));
        assert_eq!(rel(&t, "./x/../a.html").unwrap(), t.pages.join("a.html"));
        assert_eq!(rel(&t, "..").unwrap(), t.root);
    }

    #[test]
    fn nothing_folds_above_the_root() {
        let t = tree();
        denied(rel(&t, "../../secret.html"));
        denied(rel(&t, "x/../../../secret.html"));
        denied(rel(&t, "/etc/hosts"));
        denied(rel(&t, text(&t.outside.join("secret.html"))));
        denied(resolve_relative_in_root(
            &t.pages,
            &t.root,
            "style.css",
            &SitePolicy::default(),
        ));
    }

    #[test]
    fn percent_escapes_are_literal_names() {
        let t = tree();
        for encoded in ["%2e%2e/%2e%2e/secret.html", "..%2f..%2fsecret.html"] {
            assert!(matches!(rel(&t, encoded), Err(ShellError::FileNotFound(_))));
        }
    }

    #[test]
    fn folder_links_resolve_to_their_index() {
        let t = tree();
        let link = |r: &str| resolve_link_in_root(&t.root, &t.pages, r, &SitePolicy::default());
        assert!(matches!(link(".."), Err(ShellError::FileNotFound(_))));
        std::fs::write(t.root.join("index.htm"), "x").unwrap();
        assert_eq!(link("..").unwrap(), t.root.join("index.htm"));
        std::fs::write(t.root.join("index.html"), "x").unwrap();
        assert_eq!(link("..").unwrap(), t.root.join("index.html"));
        assert_eq!(link("a.html").unwrap(), t.pages.join("a.html"));
    }

    #[cfg(unix)]
    #[test]
    fn an_index_symlink_cannot_leave_the_root() {
        let t = tree();
        std::os::unix::fs::symlink(t.outside.join("secret.html"), t.pages.join("index.html"))
            .unwrap();
        denied(resolve_link_in_root(
            &t.root,
            &t.pages,
            ".",
            &SitePolicy::default(),
        ));
    }

    #[test]
    fn document_links_need_an_openable_unprotected_file() {
        let policy = SitePolicy::default().deny(".editorconfig");
        let safe = |p: &str| is_safe_document_link(Path::new(p), &policy, |_| true);
        assert!(safe("/d/readme.md"));
        for refused in [
            "/d/.env",
            "/d/.ENV.md",
            "/d/.npmrc",
            "/d/.editorconfig",
            "/d/prod.ENV",
        ] {
            assert!(!safe(refused), "{refused}");
        }
        assert!(!is_safe_document_link(
            Path::new("/d/readme.md"),
            &policy,
            |_| false
        ));
    }

    #[test]
    fn relative_documents_are_authorized_by_grant_and_containment() {
        let t = tree();
        let broker = PathBroker::with_app_name("Host");
        let page = t.pages.join("a.html");
        let entry = t.root.join("style.css");
        let auth = |root_path: Option<&str>, token: Option<&str>| {
            authorize_relative_document(&broker, "Host", text(&page), root_path, token)
        };
        let message =
            |r: Result<(PathBuf, PathBuf), ShellError>| r.unwrap_err().message().to_owned();

        assert_eq!(
            message(auth(None, None)),
            "document is not authorized; open it through Host first"
        );
        broker.grant_file(&page).unwrap();
        assert_eq!(
            auth(None, None).unwrap(),
            (t.pages.clone(), t.pages.clone())
        );
        assert_eq!(
            message(auth(Some(text(&entry)), None)),
            "site root is not authorized; open it through Host first"
        );
        broker.grant_file(&entry).unwrap();
        assert_eq!(
            auth(Some(text(&entry)), None).unwrap(),
            (t.pages.clone(), t.root.clone())
        );

        let token = broker.grant_site_root(&t.root).unwrap();
        assert_eq!(
            auth(None, Some(&token)).unwrap(),
            (t.pages.clone(), t.root.clone())
        );
        broker.revoke_site_root(&token).unwrap();
        assert_eq!(
            message(auth(None, Some(&token))),
            "unknown or revoked site root token"
        );

        std::fs::create_dir(t.root.join("other")).unwrap();
        let elsewhere = broker.grant_site_root(t.root.join("other")).unwrap();
        assert_eq!(
            message(auth(None, Some(&elsewhere))),
            "document is outside the granted site root"
        );
    }

    #[test]
    fn an_unopened_network_document_or_root_is_refused_by_text() {
        let t = tree();
        let broker = PathBroker::new();
        let page = t.root.join("index.html");
        std::fs::write(&page, "x").unwrap();
        let page = broker.grant_file(&page).unwrap();
        for network in [r"\\server\share\a.html", "//server/share/a.html"] {
            // A disk look would answer with a not-found or I/O error instead.
            denied(authorize_relative_document(&broker, "App", network, None, None).map(|r| r.0));
            denied(
                authorize_relative_document(&broker, "App", &page, Some(network), None)
                    .map(|r| r.0),
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_another_computer_is_refused_before_it_is_followed() {
        use std::os::unix::fs::symlink;
        let t = tree();
        // A link to a share is told apart by its text on every system.
        symlink("//evil/share", t.pages.join("x")).unwrap();
        symlink("//evil/share/index.html", t.pages.join("index.html")).unwrap();
        let policy = SitePolicy::default();
        // Following the link would answer with a not-found error instead.
        denied(rel(&t, "x/a.png"));
        denied(resolve_in_root(&t.root, "pages/x/a.png", &policy));
        denied(resolve_link_in_root(&t.root, &t.pages, ".", &policy));
    }

    #[test]
    fn a_chosen_root_must_contain_the_document() {
        let t = tree();
        let page = t.pages.join("a.html");
        let pick = |dir: &Path| validate_site_root_for_document(dir, &page);
        assert_eq!(pick(&t.root).unwrap(), t.root);
        std::fs::create_dir(t.root.join("other")).unwrap();
        denied(pick(&t.root.join("other")));
        assert!(matches!(
            pick(&t.root.join("style.css")),
            Err(ShellError::Invalid(_))
        ));
        denied(pick(Path::new("/")));
    }
}
