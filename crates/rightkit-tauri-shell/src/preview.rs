//! In-memory preview documents served from their own custom scheme (Orthic-Labs/rightkit#386).
//!
//! Mechanism: host `preview_protocol.rs` (`example-preview://`). A `srcdoc` iframe inherits the
//! embedding window's CSP, so previewing content that needs `'unsafe-eval'` (compiled MDX) or remote
//! `http(s)` scripts (interactive HTML) would force the MAIN window to allow both. Serving each
//! preview from its own scheme gives it its own response CSP and keeps the main window strict.
//!
//! # Security model
//!
//! * Content is registered by the app under a random token (256 bits from the OS entropy source, hex)
//!   and is served ONLY by that token. Never by file path; nothing here touches disk.
//! * A token expires after [`PreviewLimits::ttl`] and can be removed at any time ([`PreviewStore::revoke`],
//!   [`PreviewStore::revoke_all`]). An expired, revoked or unknown token answers 404 and is never
//!   reused.
//! * Each response carries a `Content-Security-Policy` chosen by the document's registered KIND from
//!   the app's own kind-to-policy map, not by the content, so a document cannot widen its own policy.
//!   The store bakes in no policy string except the deny-all [`DENY_CSP`] for refusals; the one
//!   ready-made map is [`document_preview_store`].
//! * The iframe should keep `sandbox="allow-scripts"` (never `allow-same-origin`), so the document
//!   runs in an opaque origin and cannot reach the app, IPC, or the parent DOM.
//! * Registration is bounded in per-document size, total size and entry count.
//!
//! The crate owns the store, the token rules and the response; the app owns the scheme name, the kind
//! map, the commands that register and revoke (they belong in the app's own ACL manifest and should
//! start with [`crate::caller_gate::require_app_caller`]) and the iframe:
//!
//! ```ignore
//! let store = Arc::new(PreviewStore::new([
//!     ("mdx", "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:"),
//!     ("html", "default-src 'none'; img-src data:"),
//! ])?);
//! Shell::builder("myapp").preview_protocol("myapp-preview", store.clone()) /* ... */;
//! // commands: store.register("mdx", html) -> token, store.revoke(&token)
//! // iframe src: preview_url("myapp-preview", &token)
//! ```

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::http::{header, Method, Request, Response, StatusCode};
#[cfg(feature = "host-services")]
use tauri::Manager;

use crate::error::ShellError;

/// Largest single registered document by default.
pub const MAX_PREVIEW_BYTES: usize = 64 * 1024 * 1024;
/// Largest sum of all live registered documents by default.
pub const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
/// Most live registrations at once by default.
pub const MAX_PREVIEWS: usize = 64;
/// How long a token lives by default.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60 * 60);
/// Longest token lifetime a store accepts.
pub const MAX_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const TOKEN_BYTES: usize = 32;
/// Length of a token in hex digits.
pub const TOKEN_HEX_LEN: usize = TOKEN_BYTES * 2;
const MAX_KIND_LEN: usize = 32;
const MAX_CSP_LEN: usize = 8192;

/// Served for unknown, expired or revoked tokens and for non-GET requests: nothing may load.
pub const DENY_CSP: &str = "default-src 'none'";

/// The bounds of a [`PreviewStore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewLimits {
    /// Largest single document.
    pub max_bytes: usize,
    /// Largest sum of all live documents.
    pub max_total_bytes: usize,
    /// Most live documents.
    pub max_previews: usize,
    /// Lifetime of a token from registration.
    pub ttl: Duration,
}

impl Default for PreviewLimits {
    fn default() -> Self {
        Self {
            max_bytes: MAX_PREVIEW_BYTES,
            max_total_bytes: MAX_TOTAL_BYTES,
            max_previews: MAX_PREVIEWS,
            ttl: DEFAULT_TTL,
        }
    }
}

impl PreviewLimits {
    fn validate(&self) -> Result<(), ShellError> {
        if self.max_bytes == 0
            || self.max_previews == 0
            || self.max_total_bytes < self.max_bytes
            || self.ttl.is_zero()
            || self.ttl > MAX_TTL
        {
            return Err(ShellError::Invalid(
                "preview limits need a non-zero size and count, a ttl of at most seven days, and a total of at least one document".into(),
            ));
        }
        Ok(())
    }
}

/// A document kind: `a-z`, `0-9`, `-`, `_`, starting with a letter or digit, at most 32 characters.
pub fn valid_kind(kind: &str) -> bool {
    let mut chars = kind.chars();
    kind.len() <= MAX_KIND_LEN
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
}

/// A header-safe policy: non-empty, visible ASCII and spaces only, bounded.
pub fn valid_csp(csp: &str) -> bool {
    !csp.trim().is_empty()
        && csp.len() <= MAX_CSP_LEN
        && csp.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

struct Entry {
    kind: String,
    html: Arc<[u8]>,
    expires: Instant,
}

/// In-memory, token-keyed preview documents. Share it as `Arc<PreviewStore>`: the app's register and
/// revoke commands hold one clone and [`crate::ShellBuilder::preview_protocol`] the other.
pub struct PreviewStore {
    csp: BTreeMap<String, String>,
    limits: PreviewLimits,
    inner: Mutex<HashMap<String, Entry>>,
}

fn new_token() -> Result<String, ShellError> {
    crate::entropy::random_hex(TOKEN_BYTES)
        .map_err(|_| ShellError::Other("could not generate a preview token".into()))
}

impl PreviewStore {
    /// A store with the app's kind-to-policy map and the default limits. Every kind must satisfy
    /// [`valid_kind`] and its policy [`valid_csp`]; the map needs at least one kind. The same kind
    /// given twice keeps the last policy.
    pub fn new<I, K, C>(csp_by_kind: I) -> Result<Self, ShellError>
    where
        I: IntoIterator<Item = (K, C)>,
        K: Into<String>,
        C: Into<String>,
    {
        let mut csp = BTreeMap::new();
        for (kind, policy) in csp_by_kind {
            let (kind, policy) = (kind.into(), policy.into());
            if !valid_kind(&kind) {
                return Err(ShellError::Invalid(format!(
                    "{kind:?} is not a preview kind (a-z, 0-9, '-', '_'; at most {MAX_KIND_LEN})"
                )));
            }
            if !valid_csp(&policy) {
                return Err(ShellError::Invalid(format!(
                    "the policy for preview kind {kind:?} is empty, too long or not plain ASCII"
                )));
            }
            csp.insert(kind, policy);
        }
        if csp.is_empty() {
            return Err(ShellError::Invalid(
                "a preview store needs at least one kind".into(),
            ));
        }
        Ok(Self {
            csp,
            limits: PreviewLimits::default(),
            inner: Mutex::new(HashMap::new()),
        })
    }

    /// Replace the limits (validated).
    pub fn with_limits(mut self, limits: PreviewLimits) -> Result<Self, ShellError> {
        limits.validate()?;
        self.limits = limits;
        Ok(self)
    }

    pub fn limits(&self) -> PreviewLimits {
        self.limits
    }

    /// The policy `kind` is served under, or `None` for a kind the app did not register.
    pub fn csp(&self, kind: &str) -> Option<&str> {
        self.csp.get(kind).map(String::as_str)
    }

    /// The registered kinds, sorted.
    pub fn kinds(&self) -> Vec<&str> {
        self.csp.keys().map(String::as_str).collect()
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register `html` under `kind` and return its token. Bounded by the store's limits; expired
    /// documents are dropped first and do not count. An unknown `kind` is refused.
    pub fn register(&self, kind: &str, html: String) -> Result<String, ShellError> {
        self.register_at(kind, html, Instant::now())
    }

    /// [`PreviewStore::register`] with an explicit clock (tests).
    pub fn register_at(
        &self,
        kind: &str,
        html: String,
        now: Instant,
    ) -> Result<String, ShellError> {
        if !self.csp.contains_key(kind) {
            return Err(ShellError::Invalid(format!(
                "{kind:?} is not a registered preview kind"
            )));
        }
        if html.len() > self.limits.max_bytes {
            return Err(ShellError::DocumentTooLarge(
                "preview document is too large".into(),
            ));
        }
        let mut map = self.map();
        map.retain(|_, e| e.expires > now);
        if map.len() >= self.limits.max_previews {
            return Err(ShellError::Invalid("too many open previews".into()));
        }
        let total: usize = map.values().map(|e| e.html.len()).sum();
        if total.saturating_add(html.len()) > self.limits.max_total_bytes {
            return Err(ShellError::DocumentTooLarge(
                "preview memory budget exceeded".into(),
            ));
        }
        let token = loop {
            let token = new_token()?;
            if !map.contains_key(&token) {
                break token;
            }
        };
        map.insert(
            token.clone(),
            Entry {
                kind: kind.to_owned(),
                html: Arc::from(html.into_bytes()),
                expires: now + self.limits.ttl,
            },
        );
        Ok(token)
    }

    /// Drop a registration. Unknown tokens are ignored.
    pub fn revoke(&self, token: &str) {
        self.map().remove(token);
    }

    /// Drop every registration (the window closed, the document set changed).
    pub fn revoke_all(&self) {
        self.map().clear();
    }

    /// Drop expired registrations now and return how many went.
    pub fn purge_expired(&self, now: Instant) -> usize {
        let mut map = self.map();
        let before = map.len();
        map.retain(|_, e| e.expires > now);
        before - map.len()
    }

    /// Live (unexpired as of `now`) registrations.
    pub fn len_at(&self, now: Instant) -> usize {
        self.map().values().filter(|e| e.expires > now).count()
    }

    /// Registrations held, expired ones included until the next register, lookup or purge.
    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes held by registrations, expired ones included until dropped.
    pub fn total_bytes(&self) -> usize {
        self.map().values().map(|e| e.html.len()).sum()
    }

    /// The document for a live token: its kind and bytes. An expired token is removed and answers
    /// `None`, like an unknown or revoked one.
    pub fn lookup_at(&self, token: &str, now: Instant) -> Option<(String, Arc<[u8]>)> {
        let mut map = self.map();
        let found = map
            .get(token)
            .map(|e| (e.expires > now, e.kind.clone(), Arc::clone(&e.html)));
        match found {
            Some((true, kind, html)) => Some((kind, html)),
            Some((false, _, _)) => {
                map.remove(token);
                None
            }
            None => None,
        }
    }

    /// The kind a live token was registered under, or `None` for an unknown, revoked or expired
    /// token. An app uses it to decide what else it may do with a document (host: only an
    /// interactive document may be opened in DevTools) without holding a second token table.
    pub fn kind_of(&self, token: &str) -> Option<String> {
        self.kind_of_at(token, Instant::now())
    }

    /// [`PreviewStore::kind_of`] with an explicit clock (tests).
    pub fn kind_of_at(&self, token: &str, now: Instant) -> Option<String> {
        self.lookup_at(token, now).map(|(kind, _)| kind)
    }

    /// Drop every live registration of `kind`; returns how many went. For a window that owned
    /// one kind of document and closed.
    pub fn revoke_kind(&self, kind: &str) -> usize {
        let mut map = self.map();
        let before = map.len();
        map.retain(|_, e| e.kind != kind);
        before - map.len()
    }
}

/// Document-preview kind for compiled MDX. The renderer sends it as `kind`.
pub const KIND_MDX: &str = "mdx";
/// Document-preview kind for interactive HTML. The renderer sends it as `kind`.
pub const KIND_INTERACTIVE: &str = "interactive";

/// The policy of [`KIND_MDX`]. MDX runs compiler-produced local code with `new Function`, so
/// `'unsafe-eval'` is needed, but only inside this opaque-origin document: no network, no forms, no
/// base override, data: assets only. `@rightkit/markdown-editor` carries the same text as a
/// `<meta>` (`MdxPreviewFrame.tsx`): change both together.
pub const MDX_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'";

/// Schemes [`interactive_csp`] refuses as a site scheme, on top of the ones
/// [`crate::nav::validate_internal_scheme`] refuses: each would let a page load more than the files
/// of its granted folder.
const NEVER_SITE_SCHEME: [&str; 7] = [
    "about",
    "asset",
    "blob",
    "data",
    "filesystem",
    "ipc",
    "tauri",
];

/// The policy of [`KIND_INTERACTIVE`] for an app whose site-root scheme is `site_scheme`.
///
/// Interactive HTML behaves like a browser tab for CDN-driven pages: http(s) scripts, styles and
/// fonts load. The site scheme is granted for SUBRESOURCES only and `connect-src` omits it, so a
/// page may display files from its granted root but cannot read their bytes back.
/// `@rightkit/html-editor` carries the same text as a `<meta>` (`htmlInteractive.ts`) for a page
/// shown outside the preview protocol: change both together.
///
/// `site_scheme` must be a plain custom scheme: it is written into the policy.
pub fn interactive_csp(site_scheme: &str) -> Result<String, ShellError> {
    let site = crate::nav::validate_internal_scheme(site_scheme).map_err(ShellError::Invalid)?;
    if NEVER_SITE_SCHEME.contains(&site.as_str()) {
        return Err(ShellError::Invalid(format!(
            "{site}: cannot be a preview site scheme"
        )));
    }
    Ok(format!("default-src 'none'; script-src 'unsafe-inline' {site}: blob: http: https:; style-src 'unsafe-inline' {site}: http: https:; img-src {site}: data: blob: http: https:; font-src {site}: data: http: https:; media-src {site}: data: blob: http: https:; connect-src http: https:; base-uri {site}:; form-action 'none'"))
}

/// The document-preview preset: [`KIND_MDX`] under [`MDX_CSP`] and [`KIND_INTERACTIVE`] under
/// [`interactive_csp`], with the default size, total and count limits. Serve it with
/// [`crate::ShellBuilder::preview_protocol`].
///
/// Token lifetime is the longest a store accepts ([`MAX_TTL`]): the default of one hour would
/// answer 404 to a long-open document's iframe on a webview-initiated reload.
pub fn document_preview_store(site_scheme: &str) -> Result<PreviewStore, ShellError> {
    PreviewStore::new([
        (KIND_MDX, MDX_CSP.to_owned()),
        (KIND_INTERACTIVE, interactive_csp(site_scheme)?),
    ])?
    .with_limits(PreviewLimits {
        ttl: MAX_TTL,
        ..PreviewLimits::default()
    })
}

/// The preview schemes this app registered with [`crate::ShellBuilder::preview_protocol`]. Managed
/// Tauri state, so the caller gate can refuse a webview whose page IS a preview document.
#[derive(Debug, Clone, Default)]
pub struct PreviewOrigins {
    schemes: Vec<String>,
}

impl PreviewOrigins {
    pub(crate) fn new(schemes: impl IntoIterator<Item = String>) -> Self {
        Self {
            schemes: schemes.into_iter().collect(),
        }
    }

    /// The registered scheme names, lower-case.
    pub fn schemes(&self) -> &[String] {
        &self.schemes
    }

    /// True when `url` is served by one of the preview schemes, in either of the forms a platform
    /// uses: `<scheme>://...` (macOS, Linux) or `http(s)://<scheme>.localhost/...` (Windows).
    pub fn is_preview_url(&self, url: &tauri::Url) -> bool {
        is_preview_url(&self.schemes, url)
    }
}

/// See [`PreviewOrigins::is_preview_url`].
pub fn is_preview_url(schemes: &[String], url: &tauri::Url) -> bool {
    let scheme = url.scheme().to_ascii_lowercase();
    if schemes.contains(&scheme) {
        return true;
    }
    matches!(scheme.as_str(), "http" | "https")
        && url
            .host_str()
            .map(str::to_ascii_lowercase)
            .and_then(|h| h.strip_suffix(".localhost").map(str::to_owned))
            .is_some_and(|name| schemes.contains(&name))
}

/// What the preview commands answer for a registered document: the token and the URL its iframe
/// loads. The URL is built here from the app's scheme, never taken from the renderer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PreviewHandle {
    pub token: String,
    pub url: String,
}

/// The preview service the shell's `rightkit_preview_*` commands drive (feature `host-services`):
/// one store and the scheme it is served under. Register it with
/// `crate::host::HostServicesBuilder::service` under `crate::host::ServiceId::PREVIEW`.
#[derive(Clone)]
pub struct PreviewService {
    store: Arc<PreviewStore>,
    scheme: String,
}

impl PreviewService {
    /// `scheme` must be the one the store is registered under with
    /// [`crate::ShellBuilder::preview_protocol`].
    pub fn new(store: Arc<PreviewStore>, scheme: &str) -> Result<Self, ShellError> {
        let scheme = crate::nav::validate_internal_scheme(scheme).map_err(ShellError::Invalid)?;
        Ok(Self { store, scheme })
    }

    pub fn store(&self) -> &Arc<PreviewStore> {
        &self.store
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Register `html` under `kind` and answer the token and iframe URL.
    pub fn register(&self, kind: &str, html: String) -> Result<PreviewHandle, ShellError> {
        let token = self.store.register(kind, html)?;
        let url = preview_url(&self.scheme, &token);
        Ok(PreviewHandle { token, url })
    }

    /// Revoke one token. Unknown tokens are ignored.
    pub fn revoke(&self, token: &str) {
        self.store.revoke(token);
    }

    /// Revoke every token.
    pub fn revoke_all(&self) {
        self.store.revoke_all();
    }
}

#[cfg(feature = "host-services")]
fn preview_service(
    webview: &tauri::Webview<tauri::Wry>,
    action: &str,
) -> Result<Arc<PreviewService>, crate::host::HostError> {
    let app = webview.app_handle();
    let services = crate::host::managed(app)?;
    let owned = crate::caller_gate::gather(webview)?;
    services.service_for::<PreviewService>(crate::host::ServiceId::PREVIEW, action, &owned.facts())
}

/// Register a preview document. Answers `{ token, url }`; the content is served only under a
/// kind the app registered, with that kind's policy.
#[cfg(feature = "host-services")]
#[tauri::command]
pub async fn rightkit_preview_register(
    webview: tauri::Webview<tauri::Wry>,
    kind: String,
    html: String,
) -> Result<PreviewHandle, crate::host::HostError> {
    let service = preview_service(&webview, "register")?;
    service
        .register(&kind, html)
        .map_err(crate::host::HostError::from)
}

/// Revoke one preview token.
#[cfg(feature = "host-services")]
#[tauri::command]
pub async fn rightkit_preview_revoke(
    webview: tauri::Webview<tauri::Wry>,
    token: String,
) -> Result<(), crate::host::HostError> {
    let service = preview_service(&webview, "revoke")?;
    service.revoke(&token);
    Ok(())
}

/// Revoke every preview token (the document set changed).
#[cfg(feature = "host-services")]
#[tauri::command]
pub async fn rightkit_preview_revoke_all(
    webview: tauri::Webview<tauri::Wry>,
) -> Result<(), crate::host::HostError> {
    let service = preview_service(&webview, "revoke")?;
    service.revoke_all();
    Ok(())
}

/// The URL an iframe loads for `token`, per platform convention (WebView2 maps a custom scheme to
/// `http://<scheme>.localhost/`).
pub fn preview_url(scheme: &str, token: &str) -> String {
    if cfg!(windows) {
        format!("http://{scheme}.localhost/{token}")
    } else {
        format!("{scheme}://localhost/{token}")
    }
}

fn base_response(status: StatusCode, csp: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY, csp)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn deny(status: StatusCode) -> Response<Vec<u8>> {
    base_response(status, DENY_CSP, Vec::new())
}

/// Serve a `<scheme>://localhost/<token>` request (`http://<scheme>.localhost/<token>` on Windows).
/// Only the exact token path resolves; every other path is 404, every non-GET/HEAD is 405.
pub fn serve_preview_request(
    store: &PreviewStore,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    serve_preview_request_at(store, request, Instant::now())
}

/// [`serve_preview_request`] with an explicit clock (tests).
pub fn serve_preview_request_at(
    store: &PreviewStore,
    request: &Request<Vec<u8>>,
    now: Instant,
) -> Response<Vec<u8>> {
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return deny(StatusCode::METHOD_NOT_ALLOWED);
    }
    let path = request.uri().path();
    let token = path.strip_prefix('/').unwrap_or(path);
    let token = token.strip_suffix('/').unwrap_or(token);
    if token.len() != TOKEN_HEX_LEN || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return deny(StatusCode::NOT_FOUND);
    }
    // Tokens are lowercase hex; an upper-case spelling is a different string and never resolves.
    let Some((kind, html)) = store.lookup_at(token, now) else {
        return deny(StatusCode::NOT_FOUND);
    };
    // A kind is checked at registration, so a miss here is a refusal, never a policy-less response.
    let Some(csp) = store.csp(&kind) else {
        return deny(StatusCode::NOT_FOUND);
    };
    let body = if request.method() == Method::HEAD {
        Vec::new()
    } else {
        html.to_vec()
    };
    base_response(StatusCode::OK, csp, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use tauri::http::{header, Method, Request, Response, StatusCode};

    const SCRIPTY: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:";
    const PLAIN: &str = "default-src 'none'; img-src data:";

    fn store() -> PreviewStore {
        PreviewStore::new([("scripty", SCRIPTY), ("plain", PLAIN)]).unwrap()
    }

    fn get(token: &str) -> Request<Vec<u8>> {
        Request::builder()
            .uri(format!("demo-preview://localhost/{token}"))
            .body(Vec::new())
            .unwrap()
    }

    fn csp_of(response: &Response<Vec<u8>>) -> String {
        response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn the_policy_map_is_the_apps_and_is_validated() {
        let s = store();
        assert_eq!(s.csp("scripty"), Some(SCRIPTY));
        assert_eq!(s.csp("plain"), Some(PLAIN));
        assert_eq!(s.csp("other"), None);
        assert_eq!(s.kinds(), ["plain", "scripty"]);

        assert!(PreviewStore::new(Vec::<(String, String)>::new()).is_err());
        let long_kind = "k".repeat(33);
        for bad_kind in ["", "Upper", "has space", "a/b", "-lead", long_kind.as_str()] {
            assert!(!valid_kind(bad_kind), "{bad_kind:?}");
            assert!(
                PreviewStore::new([(bad_kind, PLAIN)]).is_err(),
                "{bad_kind:?}"
            );
        }
        for bad_csp in [
            "",
            "   ",
            "default-src 'none'\r\nSet-Cookie: x=1",
            "script-src \u{e9}",
        ] {
            assert!(!valid_csp(bad_csp), "{bad_csp:?}");
            assert!(PreviewStore::new([("k", bad_csp)]).is_err(), "{bad_csp:?}");
        }
        assert!(valid_csp(PLAIN));
        // The same kind twice keeps the last policy.
        let twice = PreviewStore::new([("k", "default-src 'none'"), ("k", PLAIN)]).unwrap();
        assert_eq!(twice.csp("k"), Some(PLAIN));
    }

    #[test]
    fn tokens_are_long_random_and_distinct() {
        let s = PreviewStore::new([("plain", PLAIN)]).unwrap();
        let mut seen = HashSet::new();
        for _ in 0..40 {
            let token = s.register("plain", "<p>x</p>".into()).unwrap();
            assert_eq!(token.len(), TOKEN_HEX_LEN);
            assert!(token
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
            assert!(seen.insert(token), "a token repeated");
        }
        assert_eq!(s.len(), 40);
    }

    #[test]
    fn only_a_live_exact_token_is_served_under_its_kinds_policy() {
        let s = store();
        let a = s.register("scripty", "<p>hi</p>".into()).unwrap();
        let b = s.register("plain", "other".into()).unwrap();

        let ok = serve_preview_request(&s, &get(&a));
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.body(), b"<p>hi</p>");
        assert_eq!(csp_of(&ok), SCRIPTY);
        assert_eq!(ok.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(
            ok.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        assert_eq!(
            ok.headers().get(header::REFERRER_POLICY).unwrap(),
            "no-referrer"
        );
        let windows_style = Request::builder()
            .uri(format!("http://demo-preview.localhost/{b}"))
            .body(Vec::new())
            .unwrap();
        let other = serve_preview_request(&s, &windows_style);
        assert_eq!(csp_of(&other), PLAIN, "another kind, another policy");

        let head = Request::builder()
            .method(Method::HEAD)
            .uri(format!("demo-preview://localhost/{a}"))
            .body(Vec::new())
            .unwrap();
        let head = serve_preview_request(&s, &head);
        assert_eq!(head.status(), StatusCode::OK);
        assert!(head.body().is_empty());

        // A token one digit off is another string.
        let off_by_one = format!(
            "{}{}",
            &a[..TOKEN_HEX_LEN - 1],
            if a.ends_with('0') { '1' } else { '0' }
        );
        for uri in [
            "demo-preview://localhost/".to_owned(),
            "demo-preview://localhost/not-a-token".to_owned(),
            format!("demo-preview://localhost/{a}/extra"),
            format!("demo-preview://localhost/../{a}"),
            format!("demo-preview://localhost/{}", a.to_uppercase()),
            format!("demo-preview://localhost/{off_by_one}"),
        ] {
            let request = Request::builder().uri(&uri).body(Vec::new()).unwrap();
            let refused = serve_preview_request(&s, &request);
            assert_eq!(refused.status(), StatusCode::NOT_FOUND, "{uri}");
            assert!(refused.body().is_empty());
            assert_eq!(csp_of(&refused), DENY_CSP);
        }
        // A trailing slash is tolerated.
        let slash = Request::builder()
            .uri(format!("demo-preview://localhost/{a}/"))
            .body(Vec::new())
            .unwrap();
        assert_eq!(serve_preview_request(&s, &slash).status(), StatusCode::OK);

        let post = Request::builder()
            .method(Method::POST)
            .uri(format!("demo-preview://localhost/{a}"))
            .body(Vec::new())
            .unwrap();
        let refused = serve_preview_request(&s, &post);
        assert_eq!(refused.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(csp_of(&refused), DENY_CSP);
    }

    #[test]
    fn a_revoked_token_is_gone_and_never_reused() {
        let s = store();
        let a = s.register("plain", "a".into()).unwrap();
        s.revoke(&a);
        s.revoke("never-registered");
        let gone = serve_preview_request(&s, &get(&a));
        assert_eq!(gone.status(), StatusCode::NOT_FOUND);
        assert_eq!(csp_of(&gone), DENY_CSP);
        let again = s.register("plain", "b".into()).unwrap();
        assert_ne!(again, a);
        let c = s.register("plain", "c".into()).unwrap();
        s.revoke_all();
        assert!(s.is_empty());
        for token in [again, c] {
            assert_eq!(
                serve_preview_request(&s, &get(&token)).status(),
                StatusCode::NOT_FOUND
            );
        }
    }

    #[test]
    fn a_token_expires_after_its_ttl() {
        let ttl = Duration::from_secs(60);
        let s = store()
            .with_limits(PreviewLimits {
                ttl,
                ..PreviewLimits::default()
            })
            .unwrap();
        let t0 = Instant::now();
        let token = s.register_at("plain", "doc".into(), t0).unwrap();

        let before =
            serve_preview_request_at(&s, &get(&token), t0 + ttl - Duration::from_millis(1));
        assert_eq!(before.status(), StatusCode::OK);
        assert_eq!(s.len_at(t0 + ttl - Duration::from_millis(1)), 1);

        let after = serve_preview_request_at(&s, &get(&token), t0 + ttl);
        assert_eq!(after.status(), StatusCode::NOT_FOUND);
        assert_eq!(csp_of(&after), DENY_CSP);
        assert_eq!(s.len(), 0, "the expired entry is dropped on lookup");
        // Gone for good, even if the clock were to run backwards.
        assert_eq!(
            serve_preview_request_at(&s, &get(&token), t0).status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn expired_documents_free_their_room_and_can_be_purged() {
        let limits = PreviewLimits {
            max_previews: 2,
            ttl: Duration::from_secs(10),
            ..PreviewLimits::default()
        };
        let s = store().with_limits(limits).unwrap();
        let t0 = Instant::now();
        s.register_at("plain", "a".into(), t0).unwrap();
        s.register_at("plain", "b".into(), t0).unwrap();
        assert!(
            s.register_at("plain", "c".into(), t0 + Duration::from_secs(5))
                .is_err(),
            "full while both are live"
        );
        assert!(
            s.register_at("plain", "c".into(), t0 + Duration::from_secs(10))
                .is_ok(),
            "the expired two no longer count"
        );
        assert_eq!(s.len(), 1);
        let d = s
            .register_at("plain", "d".into(), t0 + Duration::from_secs(11))
            .unwrap();
        // `c` (registered at +10 s) expires at +20 s; `d` (at +11 s) lives until +21 s.
        assert_eq!(s.purge_expired(t0 + Duration::from_secs(20)), 1);
        assert_eq!(s.len(), 1);
        assert_eq!(
            serve_preview_request_at(&s, &get(&d), t0 + Duration::from_secs(20)).status(),
            StatusCode::OK
        );
    }

    #[test]
    fn registration_is_bounded() {
        let s = PreviewStore::new([("plain", PLAIN)])
            .unwrap()
            .with_limits(PreviewLimits {
                max_bytes: 10,
                max_total_bytes: 25,
                max_previews: 3,
                ttl: Duration::from_secs(60),
            })
            .unwrap();
        assert!(
            s.register("plain", "x".repeat(11)).is_err(),
            "one document too large"
        );
        assert!(s.is_empty());
        assert!(s.register("nope", "x".into()).is_err(), "unknown kind");
        let a = s.register("plain", "x".repeat(10)).unwrap();
        s.register("plain", "x".repeat(10)).unwrap();
        assert!(
            s.register("plain", "x".repeat(6)).is_err(),
            "26 bytes exceed the 25 byte total"
        );
        assert_eq!(s.total_bytes(), 20);
        s.register("plain", "x".repeat(5)).unwrap();
        assert!(
            s.register("plain", "x".into()).is_err(),
            "a fourth document"
        );
        // Revoking returns the room.
        s.revoke(&a);
        assert!(s.register("plain", "x".repeat(10)).is_ok());
    }

    #[test]
    fn limits_are_validated() {
        let ok = PreviewLimits::default();
        assert!(store().with_limits(ok).is_ok());
        for bad in [
            PreviewLimits { max_bytes: 0, ..ok },
            PreviewLimits {
                max_previews: 0,
                ..ok
            },
            PreviewLimits {
                ttl: Duration::ZERO,
                ..ok
            },
            PreviewLimits {
                ttl: MAX_TTL + Duration::from_secs(1),
                ..ok
            },
            PreviewLimits {
                max_bytes: 100,
                max_total_bytes: 99,
                ..ok
            },
        ] {
            assert!(store().with_limits(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn preview_urls_follow_the_platform_convention() {
        let url = preview_url("demo-preview", "abc");
        if cfg!(windows) {
            assert_eq!(url, "http://demo-preview.localhost/abc");
        } else {
            assert_eq!(url, "demo-preview://localhost/abc");
        }
    }

    // ---- qualification: kind lookup, kind revocation, preview documents, the service (PK08-5/8) ----

    #[test]
    fn kind_of_names_only_live_tokens_and_revoke_kind_drops_one_kind() {
        let s = store();
        let t0 = Instant::now();
        let a1 = s.register_at("scripty", "<a>".into(), t0).unwrap();
        let a2 = s.register_at("scripty", "<b>".into(), t0).unwrap();
        let p1 = s.register_at("plain", "<c>".into(), t0).unwrap();
        assert_eq!(s.kind_of_at(&a1, t0).as_deref(), Some("scripty"));
        assert_eq!(s.kind_of_at(&p1, t0).as_deref(), Some("plain"));
        assert_eq!(s.kind_of_at("0".repeat(TOKEN_HEX_LEN).as_str(), t0), None);
        assert_eq!(s.kind_of_at("", t0), None);
        // Dropping a kind removes exactly its documents.
        assert_eq!(s.revoke_kind("scripty"), 2);
        assert_eq!(s.kind_of_at(&a1, t0), None);
        assert_eq!(s.kind_of_at(&a2, t0), None);
        assert_eq!(s.kind_of_at(&p1, t0).as_deref(), Some("plain"));
        assert_eq!(s.revoke_kind("scripty"), 0);
        assert_eq!(s.revoke_kind("unknown-kind"), 0);
        // A revoked token is not served either.
        assert!(s.lookup_at(&a1, t0).is_none());
    }

    #[test]
    fn a_preview_document_url_is_recognised_in_both_platform_forms_and_nothing_else() {
        let schemes = vec!["demo-preview".to_owned(), "other-preview".to_owned()];
        let yes = |u: &str| is_preview_url(&schemes, &tauri::Url::parse(u).unwrap());
        assert!(yes("demo-preview://localhost/abc"));
        assert!(yes("other-preview://localhost/abc"));
        assert!(yes("http://demo-preview.localhost/abc"));
        assert!(yes("https://other-preview.localhost/abc?x=1#y"));
        assert!(!yes("tauri://localhost/"));
        assert!(!yes("http://tauri.localhost/"));
        assert!(!yes("http://demo-preview.example/abc"));
        assert!(!yes("http://sub.demo-preview.localhost/abc"));
        assert!(!yes("ftp://demo-preview.localhost/abc"));
        assert!(!yes("https://example.com/demo-preview.localhost"));
        assert!(!is_preview_url(
            &[],
            &tauri::Url::parse("demo-preview://localhost/").unwrap()
        ));
    }

    #[test]
    fn the_service_answers_a_url_built_from_its_own_scheme_and_revokes() {
        let store = Arc::new(store());
        let service = PreviewService::new(Arc::clone(&store), "demo-preview").unwrap();
        assert_eq!(service.scheme(), "demo-preview");
        let handle = service.register("plain", "<p>hi</p>".into()).unwrap();
        assert_eq!(handle.url, preview_url("demo-preview", &handle.token));
        assert_eq!(handle.token.len(), TOKEN_HEX_LEN);
        // The document the URL names is the one registered, under its kind's policy.
        let response = serve_preview_request(&store, &get(&handle.token));
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(csp_of(&response), PLAIN);
        // A kind the app never declared is refused, and nothing is registered for it.
        assert!(service.register("script-everything", "x".into()).is_err());
        assert_eq!(store.len(), 1);
        // Revoke one, then all.
        let second = service.register("plain", "<p>2</p>".into()).unwrap();
        service.revoke(&handle.token);
        service.revoke("not-a-token");
        assert!(store.lookup_at(&handle.token, Instant::now()).is_none());
        assert!(store.lookup_at(&second.token, Instant::now()).is_some());
        service.revoke_all();
        assert!(store.is_empty());
        // The scheme must be a valid internal scheme.
        assert!(PreviewService::new(Arc::clone(&store), "https").is_err());
        assert!(PreviewService::new(store, "").is_err());
    }

    #[test]
    fn a_service_handle_serialises_to_the_token_and_url_only() {
        let store = Arc::new(store());
        let service = PreviewService::new(Arc::clone(&store), "demo-preview").unwrap();
        let handle = service.register("plain", "<p>hi</p>".into()).unwrap();
        let json = serde_json::to_value(&handle).unwrap();
        let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["token", "url"]);
    }
}

#[cfg(test)]
mod document_preview_tests {
    use super::*;
    use tauri::http::{header, Request, StatusCode};

    /// The response policy decided for a kind, as the served document carries it.
    fn served_csp(store: &PreviewStore, kind: &str) -> String {
        let token = store.register(kind, "<p>hi</p>".into()).unwrap();
        let request = Request::builder()
            .uri(format!("app-preview://localhost/{token}"))
            .body(Vec::new())
            .unwrap();
        let response = serve_preview_request(store, &request);
        assert_eq!(response.status(), StatusCode::OK);
        response
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn each_preview_kind_is_served_under_its_own_policy_and_no_other_kind_is_served() {
        let store = document_preview_store("app-site").unwrap();

        let mdx = served_csp(&store, KIND_MDX);
        assert_eq!(
            mdx,
            "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob:; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none'"
        );
        assert!(
            !mdx.contains("http:") && !mdx.contains("https:"),
            "compiled MDX may run eval, so it reaches nothing outside"
        );

        let interactive = served_csp(&store, KIND_INTERACTIVE);
        assert_eq!(
            interactive,
            "default-src 'none'; script-src 'unsafe-inline' app-site: blob: http: https:; style-src 'unsafe-inline' app-site: http: https:; img-src app-site: data: blob: http: https:; font-src app-site: data: http: https:; media-src app-site: data: blob: http: https:; connect-src http: https:; base-uri app-site:; form-action 'none'"
        );
        assert!(!interactive.contains("'unsafe-eval'"));
        let connect = interactive
            .split(';')
            .map(str::trim)
            .find(|part| part.starts_with("connect-src "))
            .expect("a connect-src of its own");
        assert!(
            !connect.contains("app-site"),
            "a page may show files of its site root but not read their bytes: {connect}"
        );

        assert!(store.register("other", "x".into()).is_err());
        assert_eq!(store.limits().ttl, MAX_TTL);
    }

    #[test]
    fn a_site_scheme_that_would_widen_the_policy_is_refused() {
        for scheme in [
            "",
            "*",
            "http",
            "HTTPS",
            "ws",
            "file",
            "data",
            "Blob",
            "filesystem",
            "about",
            "asset",
            "tauri",
            "ipc",
            "app-site: *",
            "app-site; script-src *",
            "app-site https:",
            "'unsafe-eval'",
        ] {
            assert!(interactive_csp(scheme).is_err(), "{scheme:?}");
            assert!(document_preview_store(scheme).is_err(), "{scheme:?}");
        }
    }
}
