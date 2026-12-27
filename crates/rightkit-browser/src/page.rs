use crate::act::{ActResult, ActionWatch, NodeChange, NodeState, ObservationDiff, RefAction};
use crate::cdp_ext::{
    command_for, download_params, page_scale_params, parse_ax_tree, run_interceptor, summarize_ax,
    AxNode, AxSummary, DownloadBehavior, InterceptDecision, InterceptFailure, InterceptedRequest,
    PageException, PausedCommand, RequestInterceptor, INTERCEPTOR_TIMEOUT, MAX_EXCEPTIONS,
};
use crate::cookies::{self, NetscapeCookie};
use crate::design_mode::{self, DesignModeBridge, DesignModeSession, NativeGestureLatch};
use crate::error::{cdp, BrowserError, Result};
use crate::keys::{self, KeyDef};
use crate::policy::{ActionKind, AdmissionRequest, BlockedRequest, Guard, LifecycleKind};
use chromiumoxide::cdp::browser_protocol::accessibility::GetFullAxTreeParams;
use chromiumoxide::cdp::browser_protocol::dom::{
    BackendNodeId, DescribeNodeParams, ResolveNodeParams, SetFileInputFilesParams, ShadowRootType,
};
use chromiumoxide::cdp::browser_protocol::emulation::SetUserAgentOverrideParams;
use chromiumoxide::cdp::browser_protocol::fetch::{
    EnableParams as FetchEnableParams, EventRequestPaused, FailRequestParams, RequestPattern,
};
use chromiumoxide::cdp::browser_protocol::input::{
    DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType,
    MouseButton,
};
use chromiumoxide::cdp::browser_protocol::inspector::{
    EnableParams as InspectorEnableParams, EventTargetCrashed,
};
use chromiumoxide::cdp::browser_protocol::network::{
    ErrorReason, Headers, SetCookiesParams, SetExtraHttpHeadersParams,
};
use chromiumoxide::cdp::browser_protocol::page::{
    CaptureScreenshotFormat, CaptureScreenshotParams, Viewport,
};
use chromiumoxide::cdp::browser_protocol::page::{CreateIsolatedWorldParams, FrameId};
use chromiumoxide::cdp::js_protocol::runtime::{
    AddBindingParams, CallFunctionOnParams, EvaluateParams, EventBindingCalled,
    EventConsoleApiCalled, EventExceptionThrown, ExecutionContextId, ReleaseObjectGroupParams,
    RemoteObject, RemoteObjectId,
};
use chromiumoxide::page::{Page, ScreenshotParams};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Mutex};
use tokio::task::JoinHandle;

pub const MAX_CONSOLE_LINES: usize = 500;
const MAX_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct ConsoleLine {
    pub level: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ObservedNode {
    /// `r<epoch>.<n>`; valid only while the page stays unchanged.
    pub node_ref: String,
    pub role: String,
    /// Masked (`••••••••`) when `sensitive` is true.
    pub name: String,
    pub tag: String,
    pub selector: String,
    pub visible: bool,
    pub disabled: bool,
    /// True for password-like fields (`type=password`, `current-password`, `new-password`).
    /// Their name is masked; callers should mask any value they show.
    pub sensitive: bool,
    /// CDP frame id of the document the node was read from. An observation reads the main
    /// document only (iframe contents are not enumerated, see the changelog), so this is the
    /// main frame's id for every node; it does not make iframe controls observable.
    pub frame_id: String,
    /// Stable across consecutive observations of the same document for the same selector.
    /// `0` when the node has no selector (such nodes cannot be targeted by ref either).
    pub stable_id: u64,
    pub bounds: Rect,
}

#[derive(Clone, Debug, Serialize)]
pub struct Observation {
    pub page_id: String,
    pub epoch: u64,
    pub url: String,
    pub title: String,
    pub viewport: Rect,
    pub nodes: Vec<ObservedNode>,
    /// Accessibility summary of the main frame, bounded to depth [`OBSERVE_AX_DEPTH`].
    pub ax: Vec<AxSummary>,
    pub console_errors: usize,
    /// Refs/roles/names added, removed, or changed since the previous observation.
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// Depth bound for the accessibility summary in an [`Observation`].
pub const OBSERVE_AX_DEPTH: u32 = 12;

/// How long a history traversal waits for a navigation event before returning. A traversal
/// that fires no navigation (bfcache restore, same-document entry) must not hang the caller.
const HISTORY_NAVIGATION_WAIT: Duration = Duration::from_secs(10);
/// Longest wait for a load to settle after `goto` or `reload`; a load that never settles must not
/// hold the page lane forever.
const LOAD_WAIT: Duration = Duration::from_secs(60);

/// Longest accepted user-agent string, in bytes.
pub const MAX_USER_AGENT_BYTES: usize = 1024;
/// Most extra HTTP headers one [`BrowserPage::set_extra_headers`] call accepts.
pub const MAX_EXTRA_HEADERS: usize = 32;
/// Longest accepted extra-header value, in bytes.
pub const MAX_HEADER_VALUE_BYTES: usize = 8192;

/// Screenshot options for [`BrowserPage::screenshot_with`]. The default is the viewport as PNG.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenshotOptions {
    /// Capture with a transparent background (PNG only). Pair with
    /// [`BrowserPage::set_transparent_background`] for a fully transparent page.
    pub omit_background: bool,
    /// Image format; PNG by default.
    pub format: ScreenshotFormat,
    /// Capture only this region, in CSS pixels of the page. `None` captures the visible viewport
    /// (or, with a `scale`, the whole visual viewport).
    pub clip: Option<ScreenshotClip>,
    /// Output scale of the capture, a positive finite factor (`1.0` when `None`). Use it with
    /// `clip` or alone to produce a smaller image, for example a 1280 px wide frame of a wider
    /// viewport.
    pub scale: Option<f64>,
}

/// Image format of a screenshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenshotFormat {
    /// Lossless PNG.
    #[default]
    Png,
    /// JPEG at `quality`, 1 to 100.
    Jpeg { quality: u8 },
}

/// A capture region in CSS pixels of the page. `x` and `y` are at least zero; `width` and
/// `height` are positive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenshotClip {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ScreenshotClip {
    fn validate(&self) -> Result<()> {
        let finite = [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite());
        if !finite || self.x < 0.0 || self.y < 0.0 || self.width <= 0.0 || self.height <= 0.0 {
            return Err(BrowserError::Invalid(
                "screenshot clip needs finite x and y of at least 0 and a positive width and height"
                    .into(),
            ));
        }
        Ok(())
    }
}

/// RFC 9110 token characters, the only bytes a header name may contain.
fn is_header_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn has_control(value: &str) -> bool {
    value.chars().any(|c| c.is_control())
}

/// What an action addresses.
#[derive(Clone, Debug)]
pub enum Target {
    /// Ref from [`BrowserPage::observe`]; checked for staleness.
    Ref(String),
    /// A CSS selector that must match exactly one element.
    Selector(String),
    /// Viewport coordinates.
    Point(f64, f64),
}

impl Target {
    pub fn css(s: impl Into<String>) -> Self {
        Target::Selector(s.into())
    }
    pub fn node_ref(s: impl Into<String>) -> Self {
        Target::Ref(s.into())
    }
}

#[derive(Clone, Debug, Deserialize)]
struct RawNode {
    role: String,
    name: String,
    tag: String,
    selector: String,
    visible: bool,
    disabled: bool,
    #[serde(default)]
    sensitive: bool,
    bounds: Rect,
}

#[derive(Clone, Debug)]
struct RefEntry {
    selector: String,
    tag: String,
    role: String,
    name: String,
}

#[derive(Default)]
struct ObsState {
    epoch: u64,
    fingerprint: String,
    refs: HashMap<String, RefEntry>,
    previous: HashMap<String, String>,
    /// Stable ids of the previous observation's selectors (bounded by its node count).
    stable: HashMap<String, u64>,
    next_stable: u64,
    /// Identity (frame id and loader id) of the main document the refs were read from. A navigation or
    /// reload changes the loader, so a ref from before it is refused.
    frame: Option<String>,
    /// State of each selectable element in the latest observation, for the diff [`BrowserPage::act`] returns.
    sigs: HashMap<String, NodeState>,
}

/// What the request-interception pump has done on one page. Reported when a navigation
/// fails, so a timeout says how far the navigation got: no request paused (it never reached
/// the network stage), paused but not answered (the policy check did not return), or
/// continued (the request left the browser and the proxy or the server did not finish it).
#[derive(Default)]
struct InterceptStats {
    paused: std::sync::atomic::AtomicUsize,
    continued: std::sync::atomic::AtomicUsize,
    fulfilled: std::sync::atomic::AtomicUsize,
    refused: std::sync::atomic::AtomicUsize,
    errors: std::sync::atomic::AtomicUsize,
    last_error: StdMutex<Option<String>>,
}

impl InterceptStats {
    fn summary(&self) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        let mut text = format!(
            "requests paused {}, continued {}, refused {}",
            self.paused.load(Relaxed),
            self.continued.load(Relaxed),
            self.refused.load(Relaxed)
        );
        let fulfilled = self.fulfilled.load(Relaxed);
        if fulfilled > 0 {
            text.push_str(&format!(", fulfilled {fulfilled}"));
        }
        let errors = self.errors.load(Relaxed);
        if errors > 0 {
            let last = self.last_error.lock().unwrap().clone().unwrap_or_default();
            text.push_str(&format!(", {errors} not answered: {last}"));
        }
        text
    }
}

pub struct BrowserPage {
    id: String,
    /// CDP target id: the stable identity of the tab (`id` is the session's own sequence).
    target_id: String,
    inner: Page,
    console: Arc<Mutex<Vec<ConsoleLine>>>,
    obs: StdMutex<ObsState>,
    mouse: StdMutex<(f64, f64)>,
    buttons: StdMutex<i64>,
    /// Serializes mutations so concurrent callers commit in order.
    lane: Mutex<()>,
    upload_root: Option<PathBuf>,
    pumps: StdMutex<Vec<JoinHandle<()>>>,
    guard: Arc<Guard>,
    blocked: Arc<StdMutex<Vec<BlockedRequest>>>,
    intercept: Arc<InterceptStats>,
    /// Caller hook consulted after the network policy; see [`BrowserPage::set_request_interceptor`].
    interceptor: Arc<StdMutex<Option<RequestInterceptor>>>,
    /// True once this page's request-interception pump (and `Fetch.enable`) is running.
    pump_running: AtomicBool,
    /// The fixture session owns `Fetch` on this page; a caller hook cannot share it.
    fixture_fetch_owner: bool,
    exceptions: Arc<StdMutex<Vec<PageException>>>,
    exception_tx: broadcast::Sender<PageException>,
    /// Latest native input gesture (pointer press, key down) this page dispatched.
    design_gesture: Arc<NativeGestureLatch>,
    /// Isolated-world context of the design-mode picker, once enabled.
    design_context: StdMutex<Option<ExecutionContextId>>,
    /// Repeat counter behind the action-loop watchdog of [`BrowserPage::act`].
    watch: StdMutex<ActionWatch>,
}

/// Buffered capacity of an exception subscription; a slower receiver sees `Lagged`.
const EXCEPTION_CHANNEL: usize = 64;

impl BrowserPage {
    pub(crate) async fn attach(
        id: String,
        inner: Page,
        upload_root: Option<PathBuf>,
        guard: Arc<Guard>,
        fixture_fetch_owner: bool,
    ) -> Result<Self> {
        let console = Arc::new(Mutex::new(Vec::new()));
        let mut pumps = Vec::new();
        let mut ev = inner
            .event_listener::<EventConsoleApiCalled>()
            .await
            .map_err(cdp)?;
        let sink = console.clone();
        pumps.push(tokio::spawn(async move {
            while let Some(e) = ev.next().await {
                let text = e
                    .args
                    .iter()
                    .map(|a| match (&a.value, &a.description) {
                        (Some(Value::String(s)), _) => s.clone(),
                        (Some(v), _) => v.to_string(),
                        (None, Some(d)) => d.clone(),
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                push_capped(
                    &sink,
                    ConsoleLine {
                        level: format!("{:?}", e.r#type).to_lowercase(),
                        text,
                    },
                )
                .await;
            }
        }));
        let mut ex = inner
            .event_listener::<EventExceptionThrown>()
            .await
            .map_err(cdp)?;
        let sink = console.clone();
        let exceptions = Arc::new(StdMutex::new(Vec::new()));
        let (exception_tx, _) = broadcast::channel(EXCEPTION_CHANNEL);
        let (ex_log, ex_tx) = (exceptions.clone(), exception_tx.clone());
        pumps.push(tokio::spawn(async move {
            while let Some(e) = ex.next().await {
                if let Some(parsed) = serde_json::to_value(&*e)
                    .ok()
                    .and_then(|v| PageException::from_cdp_value(&v))
                {
                    {
                        let mut log = ex_log.lock().unwrap();
                        if log.len() >= MAX_EXCEPTIONS {
                            log.remove(0);
                        }
                        log.push(parsed.clone());
                    }
                    // No receiver is the normal case; the buffered list still has it.
                    let _ = ex_tx.send(parsed);
                }
                let d = &e.exception_details;
                let text = d
                    .exception
                    .as_ref()
                    .and_then(|x| x.description.clone())
                    .unwrap_or_else(|| d.text.clone());
                push_capped(
                    &sink,
                    ConsoleLine {
                        level: "exception".into(),
                        text,
                    },
                )
                .await;
            }
        }));
        // Renderer crash -> `Crash` lifecycle event for this page.
        let mut crashed = inner
            .event_listener::<EventTargetCrashed>()
            .await
            .map_err(cdp)?;
        let (g, page_id) = (guard.clone(), id.clone());
        pumps.push(tokio::spawn(async move {
            while crashed.next().await.is_some() {
                g.emit_kind(LifecycleKind::Crash, "renderer crashed", |e| {
                    e.page_id = Some(page_id.clone());
                });
            }
        }));
        inner
            .execute(InspectorEnableParams::default())
            .await
            .map_err(cdp)?;
        let blocked = Arc::new(StdMutex::new(Vec::new()));
        let intercept = Arc::new(InterceptStats::default());
        let interceptor = Arc::new(StdMutex::new(None));
        let mut pump_running = false;
        if !guard.network.unrestricted && !fixture_fetch_owner {
            // Pause every request (document, redirect hops, subresources) and
            // decide before it leaves the browser. Enabled before any navigation.
            pumps.push(
                start_intercept_pump(
                    &inner,
                    &id,
                    &guard,
                    blocked.clone(),
                    intercept.clone(),
                    interceptor.clone(),
                )
                .await?,
            );
            pump_running = true;
        }
        let target_id = inner.target_id().as_ref().to_string();
        Ok(Self {
            id,
            target_id,
            inner,
            console,
            obs: StdMutex::new(ObsState::default()),
            mouse: StdMutex::new((0.0, 0.0)),
            buttons: StdMutex::new(0),
            lane: Mutex::new(()),
            upload_root,
            pumps: StdMutex::new(pumps),
            guard,
            blocked,
            intercept,
            interceptor,
            pump_running: AtomicBool::new(pump_running),
            fixture_fetch_owner,
            exceptions,
            exception_tx,
            design_gesture: Arc::new(NativeGestureLatch::new()),
            design_context: StdMutex::new(None),
            watch: StdMutex::new(ActionWatch::default()),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The CDP target id of this tab. Unlike [`BrowserPage::id`], it is Chrome's own identity
    /// for the tab and does not change when the session renumbers pages.
    pub fn target_id(&self) -> &str {
        &self.target_id
    }

    /// Frame ids of every frame in the page (CDP `Page.getFrameTree`), read-only.
    pub async fn frames(&self) -> Result<Vec<String>> {
        let frames = self.inner.frames().await.map_err(cdp)?;
        Ok(frames.iter().map(|f| f.as_ref().to_string()).collect())
    }

    /// Install (or with `None`, remove) a caller hook that answers every request this page
    /// makes: continue, continue with changes, fulfil from memory, or fail. Redirect hops arrive
    /// as separate requests with [`InterceptedRequest::redirected_from`] set, so a hook that pins
    /// an origin revalidates each hop.
    ///
    /// The session's network policy runs first and its refusals are final; the hook only
    /// narrows what the policy allows. A hook that takes longer than 30 s fails the request.
    /// Turns on `Fetch` interception for this page when the policy had not (an unrestricted
    /// session); requests already in flight are not affected. Removing the hook lets requests
    /// through unchanged but leaves interception running. Not available on a fixture page, whose
    /// session owns `Fetch`: returns [`BrowserError::Invalid`].
    pub async fn set_request_interceptor(&self, hook: Option<RequestInterceptor>) -> Result<()> {
        if self.fixture_fetch_owner {
            return Err(BrowserError::Invalid(
                "a fixture page's session owns request interception".into(),
            ));
        }
        let install = hook.is_some();
        *self.interceptor.lock().unwrap() = hook;
        if install && !self.pump_running.swap(true, Ordering::SeqCst) {
            match start_intercept_pump(
                &self.inner,
                &self.id,
                &self.guard,
                self.blocked.clone(),
                self.intercept.clone(),
                self.interceptor.clone(),
            )
            .await
            {
                Ok(pump) => self.pumps.lock().unwrap().push(pump),
                Err(e) => {
                    self.pump_running.store(false, Ordering::SeqCst);
                    *self.interceptor.lock().unwrap() = None;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// The page's full accessibility tree (`Accessibility.getFullAXTree`), root frame, in CDP
    /// order. Ignored nodes are included and flagged. Read-only.
    pub async fn accessibility_tree(&self) -> Result<Vec<AxNode>> {
        self.ax_tree(None).await
    }

    /// The accessibility tree cut off below `depth` (root is depth 0). Use it on heavy pages,
    /// where the full tree costs too much. Read-only, like [`BrowserPage::accessibility_tree`].
    pub async fn accessibility_tree_with(&self, depth: u32) -> Result<Vec<AxNode>> {
        self.ax_tree(Some(depth)).await
    }

    async fn ax_tree(&self, depth: Option<u32>) -> Result<Vec<AxNode>> {
        let params = GetFullAxTreeParams {
            depth: depth.map(i64::from),
            ..Default::default()
        };
        let r = self.inner.execute(params).await.map_err(cdp)?;
        let wire = serde_json::to_value(&r.result).map_err(cdp)?;
        Ok(parse_ax_tree(&wire))
    }

    /// Make the page background transparent (`Emulation.setDefaultBackgroundColorOverride`
    /// with alpha 0), or restore Chrome's default with `false`. Pair with
    /// [`BrowserPage::screenshot_with`] and `omit_background` to capture alpha. Like
    /// [`BrowserPage::set_page_scale`], this changes rendering only and is not admitted.
    pub async fn set_transparent_background(&self, transparent: bool) -> Result<()> {
        use chromiumoxide::cdp::browser_protocol::dom::Rgba;
        use chromiumoxide::cdp::browser_protocol::emulation::SetDefaultBackgroundColorOverrideParams;
        let params = if transparent {
            SetDefaultBackgroundColorOverrideParams::builder()
                .color(Rgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: Some(0.0),
                })
                .build()
        } else {
            SetDefaultBackgroundColorOverrideParams::builder().build()
        };
        self.inner.execute(params).await.map_err(cdp)?;
        Ok(())
    }

    /// Uncaught exceptions and unhandled rejections seen so far (`Runtime.exceptionThrown`),
    /// oldest first, at most [`MAX_EXCEPTIONS`]. Collected from the moment
    /// the page exists, so nothing from its first navigation is missed.
    pub fn exceptions(&self) -> Vec<PageException> {
        self.exceptions.lock().unwrap().clone()
    }

    pub fn clear_exceptions(&self) {
        self.exceptions.lock().unwrap().clear();
    }

    /// Live stream of exceptions from now on. The page exists before its first navigation, so a
    /// subscriber taken before `goto` sees every exception it raises. A receiver that falls more
    /// than 64 behind gets `RecvError::Lagged`; [`BrowserPage::exceptions`] still has them.
    pub fn subscribe_exceptions(&self) -> broadcast::Receiver<PageException> {
        self.exception_tx.subscribe()
    }

    /// Set the page scale factor (pinch zoom, `Emulation.setPageScaleFactor`). Must be positive
    /// and finite. Distinct from the device scale factor of [`BrowserPage::set_viewport`].
    pub async fn set_page_scale(&self, scale: f64) -> Result<()> {
        self.inner
            .execute(page_scale_params(scale)?)
            .await
            .map_err(cdp)?;
        Ok(())
    }

    /// Choose what happens to downloads (`Browser.setDownloadBehavior`). `Allow` and
    /// `AllowAndName` need an absolute, existing directory; downloads go nowhere else.
    /// Admitted as an `Eval`-kind effect (detail `download_behavior ...`) because it lets pages
    /// write files. Applies to the browser's default context, so it covers every page of a
    /// session; a later call replaces an earlier one.
    pub async fn set_download_behavior(&self, behavior: &DownloadBehavior) -> Result<()> {
        let params = download_params(behavior)?;
        self.admit(
            ActionKind::Eval,
            None,
            None,
            Some(format!("download_behavior {behavior:?}")),
        )
        .await?;
        self.inner.execute(params).await.map_err(cdp)?;
        Ok(())
    }

    /// Override the user agent of this page (`Emulation.setUserAgentOverride`), and optionally
    /// its `Accept-Language`. Applies to this page's later requests and scripts. Admitted as an
    /// `Eval`-kind effect (detail `user_agent`).
    pub async fn set_user_agent(
        &self,
        user_agent: &str,
        accept_language: Option<&str>,
    ) -> Result<()> {
        let ua = user_agent.trim();
        if ua.is_empty() || ua.len() > MAX_USER_AGENT_BYTES || has_control(ua) {
            return Err(BrowserError::Invalid(format!(
                "user agent must be 1 to {MAX_USER_AGENT_BYTES} bytes without control characters"
            )));
        }
        let mut builder = SetUserAgentOverrideParams::builder().user_agent(ua);
        if let Some(lang) = accept_language {
            let lang = lang.trim();
            if lang.is_empty() || lang.len() > MAX_HEADER_VALUE_BYTES || has_control(lang) {
                return Err(BrowserError::Invalid(
                    "accept-language must be non-empty and free of control characters".into(),
                ));
            }
            builder = builder.accept_language(lang);
        }
        let params = builder
            .build()
            .map_err(|e| BrowserError::Invalid(format!("user agent override: {e}")))?;
        self.admit(ActionKind::Eval, None, None, Some("user_agent".into()))
            .await?;
        self.inner.execute(params).await.map_err(cdp)?;
        Ok(())
    }

    /// Send `headers` with every later request of this page (`Network.setExtraHTTPHeaders`).
    /// Each call replaces the previous set; an empty slice clears it. Names are case-insensitive
    /// and must be unique; values may not contain control characters. Admitted as an `Eval`-kind
    /// effect whose detail carries the count only: header values are never logged.
    pub async fn set_extra_headers(&self, headers: &[(String, String)]) -> Result<()> {
        if headers.len() > MAX_EXTRA_HEADERS {
            return Err(BrowserError::Invalid(format!(
                "set_extra_headers takes at most {MAX_EXTRA_HEADERS} headers"
            )));
        }
        let mut map = serde_json::Map::new();
        for (name, value) in headers {
            if !is_header_token(name) {
                return Err(BrowserError::Invalid(
                    "extra header names must be non-empty HTTP tokens".into(),
                ));
            }
            if value.len() > MAX_HEADER_VALUE_BYTES || value.contains(['\r', '\n', '\0']) {
                return Err(BrowserError::Invalid(format!(
                    "extra header value must be at most {MAX_HEADER_VALUE_BYTES} bytes without CR, LF or NUL"
                )));
            }
            let key = name.to_ascii_lowercase();
            if map.contains_key(&key) {
                return Err(BrowserError::Invalid("duplicate extra header name".into()));
            }
            map.insert(key, Value::String(value.clone()));
        }
        self.admit(
            ActionKind::Eval,
            None,
            None,
            Some(format!("extra_headers {} names", headers.len())),
        )
        .await?;
        self.inner
            .execute(SetExtraHttpHeadersParams::new(Headers::new(Value::Object(
                map,
            ))))
            .await
            .map_err(cdp)?;
        Ok(())
    }

    /// Set `cookies` in the browser profile this page belongs to (`Network.setCookies`) and
    /// return how many were set. The cookies apply to the whole profile, not to this page, and
    /// persist with a named or directory profile. A subdomain-matching cookie gets a leading dot
    /// on its domain; a host-only cookie does not. Chrome rejects the whole batch if one cookie
    /// is invalid (for example a `__Secure-` name without `secure`); the error then sets none
    /// and its text never contains a cookie value.
    ///
    /// Domain filtering, user consent and file selection belong to the caller: this sets exactly
    /// what it is given. Admitted as an `Eval`-kind effect (detail `import_cookies`, the count
    /// and the distinct domains; never names or values). An empty slice returns `Ok(0)` without
    /// contacting the browser; more than [`MAX_COOKIES`](crate::cookies::MAX_COOKIES) is refused.
    pub async fn import_cookies(&self, cookies: &[NetscapeCookie]) -> Result<usize> {
        if cookies.is_empty() {
            return Ok(0);
        }
        if cookies.len() > cookies::MAX_COOKIES {
            return Err(BrowserError::Invalid(format!(
                "import_cookies takes at most {} cookies",
                cookies::MAX_COOKIES
            )));
        }
        self.admit(
            ActionKind::Eval,
            None,
            None,
            Some(cookies::admission_detail(cookies)),
        )
        .await?;
        let _l = self.lane.lock().await;
        let params = SetCookiesParams::new(cookies::to_cdp_params(cookies));
        self.inner.execute(params).await.map_err(|e| {
            BrowserError::Cdp(format!(
                "Network.setCookies: {}",
                cookies::scrub(&e.to_string(), cookies)
            ))
        })?;
        Ok(cookies.len())
    }

    /// Requests the network policy refused on this page (redirect hops and subresources included).
    pub fn blocked_requests(&self) -> Vec<BlockedRequest> {
        self.blocked.lock().unwrap().clone()
    }

    /// Typed pre-effect admission. Reads no page state beyond the current URL.
    async fn admit(
        &self,
        action: ActionKind,
        url: Option<String>,
        target: Option<String>,
        detail: Option<String>,
    ) -> Result<()> {
        let url = match url {
            Some(u) => Some(u),
            None if self.guard.admission.is_some() => Some(self.url().await),
            None => None,
        };
        self.guard
            .admit(AdmissionRequest {
                session_id: self.guard.session_id.clone(),
                page_id: self.id.clone(),
                action,
                url,
                target,
                detail,
            })
            .await
    }

    /// Escape hatch to the underlying chromiumoxide page. It skips the admission hook and the
    /// network policy: any CDP command sent through it has no gate.
    pub fn raw(&self) -> &Page {
        &self.inner
    }

    pub(crate) fn abort_pumps(&self) {
        if let Ok(mut p) = self.pumps.lock() {
            for h in p.drain(..) {
                h.abort();
            }
        }
    }

    pub(crate) async fn close_inner(&self) -> Result<()> {
        self.abort_pumps();
        self.inner.clone().close().await.map_err(cdp)
    }

    pub async fn bring_to_front(&self) -> Result<()> {
        self.inner.bring_to_front().await.map_err(cdp)?;
        Ok(())
    }

    // ---- navigation ------------------------------------------------------

    fn invalidate(&self) {
        let mut o = self.obs.lock().unwrap();
        o.epoch += 1;
        o.refs.clear();
        o.fingerprint.clear();
        o.frame = None;
        o.sigs.clear();
        // A navigation starts a new document: its selectors do not carry stable ids over.
        o.stable.clear();
    }

    /// Waits until this new tab's own first navigation (to about:blank) has committed.
    ///
    /// A tab is created at about:blank and that navigation commits a little later. A
    /// navigation sent before then is discarded by that commit: Chrome answers it with
    /// `net::ERR_ABORTED` and no load ever follows, so the caller waits out its whole request
    /// timeout. Seen on Windows, where a new tab's renderer starts more slowly.
    ///
    /// Before the commit the tab's committed history entry has an empty URL. The tab counts
    /// as settled when that entry has a URL and the main frame's loader is the same on two
    /// consecutive polls. Bounded at two seconds, and it stops at once if Chrome does not
    /// answer, so a browser that behaves differently is not waited on.
    pub(crate) async fn settle_initial_document(&self) {
        use chromiumoxide::cdp::browser_protocol::page::{
            GetFrameTreeParams, GetNavigationHistoryParams,
        };
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut seen: Option<String> = None;
        while Instant::now() < deadline {
            let Ok(history) = self
                .inner
                .execute(GetNavigationHistoryParams::default())
                .await
            else {
                return;
            };
            let Ok(tree) = self.inner.execute(GetFrameTreeParams::default()).await else {
                return;
            };
            let committed = usize::try_from(history.result.current_index)
                .ok()
                .and_then(|index| history.result.entries.get(index))
                .is_some_and(|entry| !entry.url.is_empty());
            let loader = format!("{:?}", tree.result.frame_tree.frame.loader_id);
            if !committed {
                seen = None;
            } else if seen.as_deref() == Some(loader.as_str()) {
                return;
            } else {
                seen = Some(loader);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn goto(&self, url: &str) -> Result<()> {
        // EFF-001 order: policy, then approval; both before any side effect.
        self.guard
            .check_url(Some(&self.id), url, "Navigation")
            .await?;
        self.admit(ActionKind::Navigate, Some(url.to_string()), None, None)
            .await?;
        let _l = self.lane.lock().await;
        self.inner.goto(url).await.map_err(|e| {
            BrowserError::Cdp(format!(
                "navigate '{url}': {e} ({})",
                self.intercept.summary()
            ))
        })?;
        match tokio::time::timeout(LOAD_WAIT, self.inner.wait_for_navigation()).await {
            Ok(waited) => waited.map_err(cdp)?,
            Err(_) => {
                self.invalidate();
                return Err(BrowserError::Timeout(format!(
                    "navigate '{url}' did not finish loading"
                )));
            }
        };
        self.invalidate();
        Ok(())
    }

    pub async fn reload(&self) -> Result<()> {
        self.admit(ActionKind::Reload, None, None, None).await?;
        let _l = self.lane.lock().await;
        self.inner.reload().await.map_err(cdp)?;
        match tokio::time::timeout(LOAD_WAIT, self.inner.wait_for_navigation()).await {
            Ok(waited) => waited.map_err(cdp)?,
            Err(_) => {
                self.invalidate();
                return Err(BrowserError::Timeout(
                    "reload did not finish loading".into(),
                ));
            }
        };
        self.invalidate();
        Ok(())
    }

    pub async fn history(&self, delta: i32) -> Result<()> {
        self.admit(
            ActionKind::History,
            None,
            None,
            Some(format!("delta={delta}")),
        )
        .await?;
        let _l = self.lane.lock().await;
        self.inner
            .evaluate(format!("history.go({delta})"))
            .await
            .map_err(cdp)?;
        tokio::time::sleep(Duration::from_millis(150)).await;
        // Bounded: a traversal that fires no navigation event (bfcache, same-document entry)
        // returns once the wait elapses; the page is then read as it is.
        if let Ok(waited) =
            tokio::time::timeout(HISTORY_NAVIGATION_WAIT, self.inner.wait_for_navigation()).await
        {
            waited.map_err(cdp)?;
        }
        self.invalidate();
        Ok(())
    }

    pub async fn url(&self) -> String {
        self.inner.url().await.ok().flatten().unwrap_or_default()
    }

    pub async fn title(&self) -> String {
        self.inner
            .get_title()
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Rendered text (`document.body.innerText`).
    pub async fn text(&self) -> Result<String> {
        self.eval_internal("document.body ? document.body.innerText : ''")
            .await
            .map(|v| v.as_str().unwrap_or_default().to_string())
    }

    /// Evaluate a JS expression and return its JSON value. Script can navigate and
    /// act, so it is admitted like any other effect.
    pub async fn eval(&self, expr: &str) -> Result<Value> {
        self.admit(
            ActionKind::Eval,
            None,
            None,
            Some(expr.chars().take(2000).collect()),
        )
        .await?;
        self.eval_internal(expr).await
    }

    /// Runtime-owned evaluation (observation, geometry); never user script.
    async fn eval_internal(&self, expr: &str) -> Result<Value> {
        let r = self.inner.evaluate(expr).await.map_err(cdp)?;
        Ok(r.value().cloned().unwrap_or(Value::Null))
    }

    pub async fn set_viewport(&self, width: u32, height: u32, scale: f64) -> Result<()> {
        use chromiumoxide::cdp::browser_protocol::emulation::SetDeviceMetricsOverrideParams;
        self.inner
            .execute(SetDeviceMetricsOverrideParams::new(
                i64::from(width),
                i64::from(height),
                scale,
                false,
            ))
            .await
            .map_err(cdp)?;
        Ok(())
    }

    // ---- design mode -----------------------------------------------------

    /// Enable the element picker for the current document. It runs in a fresh isolated world
    /// and reports through a `Runtime.addBinding` function bound only to that world, so page
    /// script can neither see nor forge picker messages. Prompt submissions are delivered only
    /// when one native input gesture (a pointer press or key down this page dispatched)
    /// authorizes them; see [`DesignModeBridge`]. Call once per document; navigation ends the
    /// picker and requires a new call with a new nonce.
    pub async fn enable_design_mode(&self, nonce: &str) -> Result<DesignModeSession> {
        let script = design_mode::build_design_mode_script(nonce)?;
        let mut bridge = DesignModeBridge::new(nonce)?;
        let frame_id = self
            .inner
            .mainframe()
            .await
            .map_err(cdp)?
            .ok_or_else(|| BrowserError::Invalid("no main frame".into()))?;
        let mut events = self
            .inner
            .event_listener::<EventBindingCalled>()
            .await
            .map_err(cdp)?;
        let mut add = AddBindingParams::new(bridge.binding_name());
        add.execution_context_name = Some(bridge.world_name());
        self.inner.execute(add).await.map_err(cdp)?;
        let mut world = CreateIsolatedWorldParams::new(frame_id);
        world.world_name = Some(bridge.world_name());
        world.grant_univeral_access = Some(false);
        let context = self
            .inner
            .execute(world)
            .await
            .map_err(cdp)?
            .result
            .execution_context_id;
        *self.design_context.lock().unwrap() = Some(context);
        let eval = EvaluateParams::builder()
            .expression(script)
            .context_id(context)
            .build()
            .map_err(BrowserError::Invalid)?;
        self.inner.execute(eval).await.map_err(cdp)?;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let gesture = self.design_gesture.clone();
        let pump = tokio::spawn(async move {
            while let Some(e) = events.next().await {
                let marker = bridge.accept(
                    &e.name,
                    &e.payload,
                    e.execution_context_id == context,
                    &gesture,
                    design_mode::now_ms(),
                );
                if let Some(marker) = marker {
                    if tx.send(marker).is_err() {
                        break;
                    }
                }
            }
        });
        self.pumps.lock().unwrap().push(pump);
        Ok(DesignModeSession { events: rx })
    }

    /// Show the outcome of a submission in the picker popup (`window.__omniOnDesignResult`
    /// in the picker's isolated world).
    pub async fn design_mode_result(&self, id: u64, ok: bool, message: &str) -> Result<()> {
        let context = (*self.design_context.lock().unwrap())
            .ok_or_else(|| BrowserError::Invalid("design mode is not enabled".into()))?;
        let arg = serde_json::json!({"id": id, "ok": ok, "message": message});
        let eval = EvaluateParams::builder()
            .expression(format!(
                "window.__omniOnDesignResult && window.__omniOnDesignResult({arg})"
            ))
            .context_id(context)
            .build()
            .map_err(BrowserError::Invalid)?;
        self.inner.execute(eval).await.map_err(cdp)?;
        Ok(())
    }

    // ---- observation -----------------------------------------------------

    /// Compact tree of the page's controls, each with a ref (`r<epoch>.<n>`). A ref is accepted only in the
    /// epoch it was issued in, for the document it was read from, and while the element behind it still has
    /// the tag, role and name it had here; see [`BrowserPage::act`].
    pub async fn observe(&self) -> Result<Observation> {
        let _l = self.lane.lock().await;
        self.observe_locked().await
    }

    /// Caller holds the lane.
    async fn observe_locked(&self) -> Result<Observation> {
        let frame_sig = self.frame_signature().await?;
        let frame_id = self
            .inner
            .mainframe()
            .await
            .map_err(cdp)?
            .map(|f| f.as_ref().to_string())
            .unwrap_or_default();
        let ax = summarize_ax(&self.ax_tree(Some(OBSERVE_AX_DEPTH)).await?);
        let raw: Vec<RawNode> = self
            .inner
            .evaluate(observe_js())
            .await
            .map_err(cdp)?
            .into_value()
            .map_err(|e| BrowserError::Cdp(format!("decode observation: {e}")))?;
        let viewport: Rect = self
            .inner
            .evaluate("({x:0,y:0,width:window.innerWidth,height:window.innerHeight})")
            .await
            .map_err(cdp)?
            .into_value()
            .map_err(cdp)?;
        let fingerprint = raw
            .iter()
            .map(|n| {
                format!(
                    "{}|{}|{}|{}|{}",
                    n.selector, n.role, n.name, n.visible, n.disabled
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        // The document must be the same one at the end of the read as at the start, or the nodes and the
        // identity above describe two different pages.
        if self.frame_signature().await? != frame_sig {
            return Err(BrowserError::Cdp(
                "the document was replaced during observation; observe again".into(),
            ));
        }
        let (epoch, nodes, added, removed) = {
            let mut o = self.obs.lock().unwrap();
            // A replaced document advances the epoch even when its controls look the same, so refs from the
            // old document are refused rather than matched by selector in the new one.
            if o.fingerprint != fingerprint || o.frame.as_deref() != Some(frame_sig.as_str()) {
                o.epoch += 1;
                o.fingerprint = fingerprint;
            }
            o.frame = Some(frame_sig.clone());
            let epoch = o.epoch;
            o.refs.clear();
            let mut cur = HashMap::new();
            let mut cur_stable: HashMap<String, u64> = HashMap::new();
            let mut cur_sigs: HashMap<String, NodeState> = HashMap::new();
            let mut nodes = Vec::new();
            for (i, n) in raw.into_iter().enumerate() {
                let name = if n.sensitive {
                    "••••••••".to_string()
                } else {
                    n.name.clone()
                };
                let node_ref = format!("r{epoch}.{}", i + 1);
                let stable_id = if n.selector.is_empty() {
                    0
                } else {
                    let existing = o.stable.get(&n.selector).copied();
                    let id = match existing {
                        Some(id) => id,
                        None => {
                            o.next_stable += 1;
                            o.next_stable
                        }
                    };
                    cur_stable.insert(n.selector.clone(), id);
                    id
                };
                if !n.selector.is_empty() {
                    o.refs.insert(
                        node_ref.clone(),
                        RefEntry {
                            selector: n.selector.clone(),
                            tag: n.tag.clone(),
                            role: n.role.clone(),
                            name: name.clone(),
                        },
                    );
                    cur.insert(n.selector.clone(), format!("{}|{}", n.role, name));
                }
                let node = ObservedNode {
                    node_ref,
                    role: n.role,
                    name,
                    tag: n.tag,
                    selector: n.selector,
                    visible: n.visible,
                    disabled: n.disabled,
                    sensitive: n.sensitive,
                    frame_id: frame_id.clone(),
                    stable_id,
                    bounds: n.bounds,
                };
                if !node.selector.is_empty() {
                    cur_sigs.insert(node.selector.clone(), NodeState::of(&node));
                }
                nodes.push(node);
            }
            o.stable = cur_stable;
            o.sigs = cur_sigs;
            let added = cur
                .keys()
                .filter(|k| !o.previous.contains_key(*k))
                .cloned()
                .collect();
            let removed = o
                .previous
                .keys()
                .filter(|k| !cur.contains_key(*k))
                .cloned()
                .collect();
            o.previous = cur;
            (epoch, nodes, added, removed)
        };
        let console_errors = self.console_error_count().await;
        Ok(Observation {
            page_id: self.id.clone(),
            epoch,
            url: self.url().await,
            title: self.title().await,
            viewport,
            nodes,
            ax,
            console_errors,
            added,
            removed,
        })
    }

    /// Resolve a target to a unique CSS selector, rejecting stale refs.
    async fn resolve(&self, target: &Target) -> Result<Option<String>> {
        match target {
            Target::Point(..) => Ok(None),
            Target::Selector(s) => {
                self.unique(s).await?;
                Ok(Some(s.clone()))
            }
            Target::Ref(r) => {
                let (entry, current_epoch) = {
                    let o = self.obs.lock().unwrap();
                    (o.refs.get(r).cloned(), o.epoch)
                };
                let entry = entry.ok_or_else(|| BrowserError::StaleRef(r.clone()))?;
                let ref_epoch: u64 = r
                    .trim_start_matches('r')
                    .split('.')
                    .next()
                    .and_then(|e| e.parse().ok())
                    .unwrap_or(0);
                if ref_epoch != current_epoch {
                    return Err(BrowserError::StaleRef(r.clone()));
                }
                // The document the ref was read from must still be the page's document: a navigation or
                // reload replaced the frame, and a selector can match a different element in the new one.
                let seen = self.obs.lock().unwrap().frame.clone();
                if seen.as_deref() != Some(self.frame_signature().await?.as_str()) {
                    return Err(BrowserError::StaleRef(r.clone()));
                }
                // Identity check: the element behind the selector must still have the tag, the role and the
                // name it had when it was observed, else the page changed under the ref. Role is compared
                // as `observe` computed it (the `role` attribute, else the tag's implied role), so a
                // same-tag element that takes over a selector with another role is refused.
                let script = ELEMENT_IDENTITY_JS
                    .replace("__ROLE__", ROLE_EXPR)
                    .replace("__SELECTOR__", &js(&entry.selector));
                let sig = self.eval_internal(&script).await?;
                let text = |k: &str| sig.get(k).and_then(Value::as_str);
                let same_tag = text("tag") == Some(entry.tag.as_str());
                let same_role = text("role") == Some(entry.role.as_str());
                let same_name = text("name") == Some(entry.name.as_str());
                // An editable control's text changes as the user types, so its name is not compared.
                let editable = matches!(entry.tag.as_str(), "input" | "textarea" | "select");
                if !(same_tag && same_role && (same_name || editable)) {
                    return Err(BrowserError::StaleRef(r.clone()));
                }
                Ok(Some(entry.selector))
            }
        }
    }

    /// Identity of the main document: its frame id and its loader id. A navigation or reload gives the frame a
    /// new loader; a same-document change (history API, hash) does not.
    async fn frame_signature(&self) -> Result<String> {
        use chromiumoxide::cdp::browser_protocol::page::GetFrameTreeParams;
        let tree = self
            .inner
            .execute(GetFrameTreeParams::default())
            .await
            .map_err(cdp)?;
        let frame = &tree.result.frame_tree.frame;
        Ok(format!("{:?}|{:?}", frame.id, frame.loader_id))
    }

    /// Run one action on an observed ref and return what it changed.
    ///
    /// Before anything happens the ref is checked: it must be from the page's current epoch, the document it
    /// was read from must still be the page's document, and the element behind it must still have the tag,
    /// role and name it had at observe. Any mismatch is [`BrowserError::StaleRef`]. The action is then
    /// admitted (the hook sees the ref and the element's role and name), run under the page lane, and the
    /// page is observed again under that same lane hold, so nothing else acts in between. The returned
    /// [`ObservationDiff`] says what appeared, disappeared or changed; when the epoch moved, earlier refs are
    /// refused and the diff carries the new refs of what is new.
    ///
    /// The watchdog counts an action that left no diff (or failed) against its ref. After
    /// [`DEFAULT_ACTION_LOOP_LIMIT`](crate::DEFAULT_ACTION_LOOP_LIMIT) such repeats (see
    /// [`BrowserPage::set_action_loop_limit`]) the next identical action is refused with
    /// [`BrowserError::ActionLoop`], and so is every action after it until
    /// [`BrowserPage::reset_action_watch`].
    pub async fn act(&self, node_ref: &str, action: &RefAction) -> Result<ActResult> {
        let key = action.watch_key(node_ref);
        self.watch.lock().unwrap().before(&key)?;
        match self.act_once(node_ref, action).await {
            Ok(mut result) => {
                result.repeats = self
                    .watch
                    .lock()
                    .unwrap()
                    .after(key, result.diff.is_empty());
                Ok(result)
            }
            Err(e) => {
                self.watch.lock().unwrap().after(key, true);
                Err(e)
            }
        }
    }

    /// Set how many identical no-diff actions [`BrowserPage::act`] allows (at least 1).
    pub fn set_action_loop_limit(&self, limit: u32) -> Result<()> {
        self.watch.lock().unwrap().set_limit(limit)
    }

    /// Clear the watchdog's count and its stop. Call it when a person or the host decided the run may go on.
    pub fn reset_action_watch(&self) {
        self.watch.lock().unwrap().reset();
    }

    async fn act_once(&self, node_ref: &str, action: &RefAction) -> Result<ActResult> {
        let target = Target::Ref(node_ref.to_string());
        let element = {
            let o = self.obs.lock().unwrap();
            o.refs
                .get(node_ref)
                .map(|e| format!("element role={} name={}", e.role, e.name))
        };
        let (kind, detail) = action.admission();
        let detail = match (detail, element) {
            (Some(d), Some(e)) => Some(format!("{d}; {e}")),
            (Some(d), None) => Some(d),
            (None, e) => e,
        };
        self.admit(kind, None, Some(describe(&target)), detail)
            .await?;
        let _l = self.lane.lock().await;
        let url_before = self.url().await;
        let (epoch_before, before, frame_before) = {
            let o = self.obs.lock().unwrap();
            (o.epoch, o.sigs.clone(), o.frame.clone())
        };
        match action {
            RefAction::Click => self.click_n(&target, 1).await?,
            RefAction::DoubleClick => self.click_n(&target, 2).await?,
            RefAction::Hover => {
                let (x, y) = self.point_of(&target).await?;
                self.move_to(x, y).await?;
            }
            RefAction::Fill { text, clear } => self.fill_locked(&target, text, *clear).await?,
            RefAction::SelectOption { value } => self.select_locked(&target, value).await?,
        }
        let obs = self.observe_after_action().await?;
        let document_replaced = self.obs.lock().unwrap().frame != frame_before;
        let mut added = Vec::new();
        let mut changed = Vec::new();
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for n in &obs.nodes {
            if n.selector.is_empty() {
                continue;
            }
            seen.insert(n.selector.as_str());
            match before.get(&n.selector) {
                None => added.push(n.clone()),
                Some(b) => {
                    let a = NodeState::of(n);
                    if *b != a {
                        changed.push(NodeChange {
                            node_ref: n.node_ref.clone(),
                            selector: n.selector.clone(),
                            before: b.clone(),
                            after: a,
                        });
                    }
                }
            }
        }
        let mut removed: Vec<String> = before
            .keys()
            .filter(|k| !seen.contains(k.as_str()))
            .cloned()
            .collect();
        removed.sort();
        Ok(ActResult {
            page_id: obs.page_id.clone(),
            node_ref: node_ref.to_string(),
            epoch: obs.epoch,
            diff: ObservationDiff {
                epoch_before,
                epoch_after: obs.epoch,
                url_before,
                url_after: obs.url.clone(),
                document_replaced,
                added,
                removed,
                changed,
            },
            repeats: 0,
        })
    }

    /// Observe once the action's effect has settled. An action can start a navigation; an observation that
    /// straddles the document swap fails, so it is tried again a few times. Caller holds the lane.
    async fn observe_after_action(&self) -> Result<Observation> {
        let mut last = None;
        for attempt in 0..4u32 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            match self.observe_locked().await {
                Ok(obs) => return Ok(obs),
                Err(e) => last = Some(e),
            }
        }
        Err(BrowserError::Cdp(format!(
            "the action ran, but the page could not be observed afterwards: {}",
            last.map(|e| e.to_string()).unwrap_or_default()
        )))
    }

    async fn unique(&self, selector: &str) -> Result<()> {
        let n = self
            .eval_internal(&format!(
                "document.querySelectorAll({}).length",
                js(selector)
            ))
            .await?
            .as_u64()
            .unwrap_or(0);
        match n {
            1 => Ok(()),
            0 => Err(BrowserError::NoElement(selector.into())),
            n => Err(BrowserError::Ambiguous(selector.into(), n)),
        }
    }

    /// Scroll into view, return the centre point, and verify nothing covers it.
    async fn point_of(&self, target: &Target) -> Result<(f64, f64)> {
        if let Target::Point(x, y) = target {
            return Ok((*x, *y));
        }
        let sel = self.resolve(target).await?.expect("selector");
        let v = self
            .eval(&format!(
                "(()=>{{const e=document.querySelector({s});e.scrollIntoView({{block:'center',inline:'center'}});\
                 const r=e.getBoundingClientRect();if(r.width<=0||r.height<=0)return null;\
                 const x=r.x+r.width/2,y=r.y+r.height/2;const t=document.elementFromPoint(x,y);\
                 const hit=!!t&&(t===e||e.contains(t)||t.contains(e));return {{x,y,hit}}}})()",
                s = js(&sel)
            ))
            .await?;
        if v.is_null() {
            return Err(BrowserError::NotInteractable(sel));
        }
        if v.get("hit").and_then(Value::as_bool) != Some(true) {
            return Err(BrowserError::NotInteractable(format!(
                "{sel} (covered by another element)"
            )));
        }
        Ok((
            v["x"].as_f64().unwrap_or(0.0),
            v["y"].as_f64().unwrap_or(0.0),
        ))
    }

    // ---- real pointer input ----------------------------------------------

    async fn mouse_event(
        &self,
        kind: DispatchMouseEventType,
        x: f64,
        y: f64,
        button: MouseButton,
        click_count: i64,
    ) -> Result<()> {
        if matches!(kind, DispatchMouseEventType::MousePressed) {
            self.design_gesture.stamp();
        }
        let mut p = DispatchMouseEventParams::new(kind.clone(), x, y);
        p.button = Some(button);
        p.click_count = Some(click_count);
        p.buttons = Some(match kind {
            DispatchMouseEventType::MousePressed => 1,
            DispatchMouseEventType::MouseReleased => 0,
            _ => *self.buttons.lock().unwrap(),
        });
        self.inner.execute(p).await.map_err(cdp)?;
        *self.mouse.lock().unwrap() = (x, y);
        Ok(())
    }

    async fn move_to(&self, x: f64, y: f64) -> Result<()> {
        self.mouse_event(
            DispatchMouseEventType::MouseMoved,
            x,
            y,
            MouseButton::None,
            0,
        )
        .await
    }

    pub async fn hover(&self, target: &Target) -> Result<()> {
        self.admit(ActionKind::Hover, None, Some(describe(target)), None)
            .await?;
        let _l = self.lane.lock().await;
        let (x, y) = self.point_of(target).await?;
        self.move_to(x, y).await
    }

    pub async fn click(&self, target: &Target) -> Result<()> {
        self.admit(ActionKind::Click, None, Some(describe(target)), None)
            .await?;
        let _l = self.lane.lock().await;
        self.click_n(target, 1).await
    }

    pub async fn double_click(&self, target: &Target) -> Result<()> {
        self.admit(ActionKind::DoubleClick, None, Some(describe(target)), None)
            .await?;
        let _l = self.lane.lock().await;
        self.click_n(target, 2).await
    }

    /// Caller holds the lane.
    async fn click_n(&self, target: &Target, count: i64) -> Result<()> {
        let (x, y) = self.point_of(target).await?;
        self.move_to(x, y).await?;
        for n in 1..=count {
            self.mouse_event(
                DispatchMouseEventType::MousePressed,
                x,
                y,
                MouseButton::Left,
                n,
            )
            .await?;
            self.mouse_event(
                DispatchMouseEventType::MouseReleased,
                x,
                y,
                MouseButton::Left,
                n,
            )
            .await?;
        }
        Ok(())
    }

    /// Press at `from`, move in `steps` increments, release at `to`.
    pub async fn drag(&self, from: &Target, to: &Target, steps: u32) -> Result<()> {
        self.admit(
            ActionKind::Drag,
            None,
            Some(format!("{} -> {}", describe(from), describe(to))),
            None,
        )
        .await?;
        let _l = self.lane.lock().await;
        let (x0, y0) = self.point_of(from).await?;
        let (x1, y1) = self.point_of(to).await?;
        self.move_to(x0, y0).await?;
        self.mouse_event(
            DispatchMouseEventType::MousePressed,
            x0,
            y0,
            MouseButton::Left,
            1,
        )
        .await?;
        *self.buttons.lock().unwrap() = 1;
        let steps = steps.max(1);
        let moved = async {
            for i in 1..=steps {
                let t = f64::from(i) / f64::from(steps);
                self.mouse_event(
                    DispatchMouseEventType::MouseMoved,
                    x0 + (x1 - x0) * t,
                    y0 + (y1 - y0) * t,
                    MouseButton::Left,
                    0,
                )
                .await?;
            }
            Ok::<(), BrowserError>(())
        }
        .await;
        if let Err(error) = moved {
            // A failed drag must not leave the left button held in the page.
            *self.buttons.lock().unwrap() = 0;
            let _ = self
                .mouse_event(
                    DispatchMouseEventType::MouseReleased,
                    x0,
                    y0,
                    MouseButton::Left,
                    1,
                )
                .await;
            return Err(error);
        }
        *self.buttons.lock().unwrap() = 0;
        self.mouse_event(
            DispatchMouseEventType::MouseReleased,
            x1,
            y1,
            MouseButton::Left,
            1,
        )
        .await
    }

    /// Mouse-wheel scroll at the target (or viewport centre when `None`).
    pub async fn wheel(&self, at: Option<&Target>, dx: f64, dy: f64) -> Result<()> {
        self.admit(
            ActionKind::Wheel,
            None,
            at.map(describe),
            Some(format!("dx={dx} dy={dy}")),
        )
        .await?;
        let _l = self.lane.lock().await;
        let (x, y) = match at {
            Some(t) => self.point_of(t).await?,
            None => {
                let v = self
                    .eval_internal("({x:innerWidth/2,y:innerHeight/2})")
                    .await?;
                (
                    v["x"].as_f64().unwrap_or(100.0),
                    v["y"].as_f64().unwrap_or(100.0),
                )
            }
        };
        let mut p = DispatchMouseEventParams::new(DispatchMouseEventType::MouseWheel, x, y);
        p.delta_x = Some(dx);
        p.delta_y = Some(dy);
        self.inner.execute(p).await.map_err(cdp)?;
        Ok(())
    }

    /// Programmatic scroll (`scrollBy`) of the element at `target`, or of the window when
    /// `None`. Use it where a wheel event at the element's centre is wrong: a covered element,
    /// or one that is not scrollable under the pointer. Selectors and refs must resolve to one
    /// element; a point scrolls the element under it. No element at a point is an error.
    pub async fn scroll_by(&self, target: Option<&Target>, dx: f64, dy: f64) -> Result<()> {
        if !dx.is_finite() || !dy.is_finite() {
            return Err(BrowserError::Invalid(format!(
                "scroll offsets must be finite, got dx={dx} dy={dy}"
            )));
        }
        self.admit(
            ActionKind::Wheel,
            None,
            target.map(describe),
            Some(format!("scroll_by dx={dx} dy={dy}")),
        )
        .await?;
        let _l = self.lane.lock().await;
        let offset = format!("{{left:{dx},top:{dy}}}");
        let found = match target {
            None => {
                self.eval_internal(&format!(
                    "(()=>{{window.scrollBy({offset});return true}})()"
                ))
                .await?
            }
            Some(Target::Point(x, y)) => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(BrowserError::Invalid(format!(
                        "scroll point must be finite, got {x},{y}"
                    )));
                }
                self.eval_internal(&format!(
                    "(()=>{{const e=document.elementFromPoint({x},{y});if(!e)return false;e.scrollBy({offset});return true}})()"
                ))
                .await?
            }
            Some(t) => {
                let sel = self.resolve(t).await?.expect("selector");
                self.eval_internal(&format!(
                    "(()=>{{const e=document.querySelector({});if(!e)return false;e.scrollBy({offset});return true}})()",
                    js(&sel)
                ))
                .await?
            }
        };
        if found.as_bool() != Some(true) {
            return Err(BrowserError::NoElement(
                target.map(describe).unwrap_or_default(),
            ));
        }
        Ok(())
    }

    // ---- real keyboard input ---------------------------------------------

    async fn key_event(
        &self,
        kind: DispatchKeyEventType,
        d: &KeyDef,
        mods: i64,
        with_text: bool,
    ) -> Result<()> {
        let down = matches!(
            kind,
            DispatchKeyEventType::KeyDown | DispatchKeyEventType::RawKeyDown
        );
        let consented = self.guard.consented.load(Ordering::SeqCst);
        let text = with_text && d.text.is_some();
        let mut sent = false;
        for step in key_steps(kind, &d.key, text, consented) {
            match step {
                KeyStep::CheckFocus => {
                    if let Err(refused) = self.refuse_password_input(&d.key).await {
                        // Refused between the key going down and its text: let the key up, so the
                        // page does not see it held.
                        if sent {
                            let _ = self
                                .send_key(DispatchKeyEventType::KeyUp, d, mods, false)
                                .await;
                        }
                        return Err(refused);
                    }
                }
                KeyStep::Event(kind, with_text) => {
                    if down {
                        self.design_gesture.stamp();
                    }
                    self.send_key(kind, d, mods, with_text).await?;
                    sent = true;
                }
            }
        }
        Ok(())
    }

    async fn send_key(
        &self,
        kind: DispatchKeyEventType,
        d: &KeyDef,
        mods: i64,
        with_text: bool,
    ) -> Result<()> {
        let mut p = DispatchKeyEventParams::new(kind);
        p.modifiers = Some(mods);
        p.key = Some(d.key.clone());
        if !d.code.is_empty() {
            p.code = Some(d.code.clone());
        }
        p.windows_virtual_key_code = Some(d.vk);
        p.native_virtual_key_code = Some(d.vk);
        if with_text {
            p.text = d.text.clone();
            p.unmodified_text = d.text.clone();
        }
        self.inner.execute(p).await.map_err(cdp)?;
        Ok(())
    }

    /// In a consented real-profile session, refuses a key that could write into the element that
    /// has focus now when that element is a password field or cannot be seen into. Asked before
    /// every key, because an earlier key or the page can move the focus.
    async fn refuse_password_input(&self, key: &str) -> Result<()> {
        if !self.guard.consented.load(Ordering::SeqCst) || keeps_field(key) {
            return Ok(());
        }
        if self.focus_takes_input().await? {
            return Ok(());
        }
        Err(BrowserError::Denied(
            "typing into a password field, or a field that cannot be checked, is refused".into(),
        ))
    }

    /// False when the element that has focus is a password field. DevTools follows the focus
    /// through closed shadow roots and frames, and the questions are put in an isolated world,
    /// where the page's scripts cannot answer them. A frame DevTools cannot show is not allowed.
    async fn focus_takes_input(&self) -> Result<bool> {
        // A frame or the page can navigate under the walk, which ends its contexts and nodes.
        let mut answer = self.walk_focus().await;
        if answer.is_err() {
            answer = self.walk_focus().await;
        }
        let _ = self
            .inner
            .execute(ReleaseObjectGroupParams::new(FOCUS_WORLD))
            .await;
        answer
    }

    async fn walk_focus(&self) -> Result<bool> {
        let frame = self
            .inner
            .mainframe()
            .await
            .map_err(cdp)?
            .ok_or_else(|| BrowserError::Invalid("the page has no main frame".into()))?;
        let mut context = self.focus_world(frame).await?;
        let mut document = EvaluateParams::new("document");
        document.context_id = Some(context);
        document.object_group = Some(FOCUS_WORLD.into());
        let document = self.inner.execute(document).await.map_err(cdp)?;
        let document =
            document.result.result.object_id.clone().ok_or_else(|| {
                BrowserError::Invalid("the page's document cannot be read".into())
            })?;
        let Some(mut element) = self.active_element(document).await? else {
            return Ok(true);
        };
        // Each turn goes one shadow root or frame deeper, so it ends with the document.
        'deeper: loop {
            let node = self
                .inner
                .execute(DescribeNodeParams {
                    object_id: Some(element.clone()),
                    depth: Some(1),
                    pierce: Some(true),
                    ..Default::default()
                })
                .await
                .map_err(cdp)?
                .result
                .node
                .clone();
            if let Some(inside) = &node.content_document {
                let frame = node
                    .frame_id
                    .clone()
                    .ok_or_else(|| BrowserError::Invalid("the focused frame has no id".into()))?;
                context = self.focus_world(frame).await?;
                let inside = self.node_in(inside.backend_node_id, context).await?;
                match self.active_element(inside).await? {
                    Some(next) => {
                        element = next;
                        continue;
                    }
                    None => return Ok(true),
                }
            }
            // A frame owner (`iframe`, `object`, `embed`) whose document is in another process.
            // The root element names its own frame and owns none.
            if (node.frame_id.is_some() && node.local_name != "html")
                || matches!(node.local_name.as_str(), "iframe" | "frame")
            {
                return Ok(false);
            }
            for root in node.shadow_roots.iter().flatten() {
                if root.shadow_root_type == Some(ShadowRootType::UserAgent) {
                    continue;
                }
                let root = self.node_in(root.backend_node_id, context).await?;
                if let Some(next) = self.active_element(root).await? {
                    element = next;
                    continue 'deeper;
                }
            }
            let password = self.call_on(element, IS_PASSWORD_FIELD_JS, true).await?;
            return Ok(password.value.as_ref().and_then(Value::as_bool) == Some(false));
        }
    }

    async fn focus_world(&self, frame: FrameId) -> Result<ExecutionContextId> {
        let mut world = CreateIsolatedWorldParams::new(frame);
        world.world_name = Some(FOCUS_WORLD.into());
        world.grant_univeral_access = Some(false);
        let made = self.inner.execute(world).await.map_err(cdp)?;
        Ok(made.result.execution_context_id)
    }

    async fn node_in(
        &self,
        node: BackendNodeId,
        context: ExecutionContextId,
    ) -> Result<RemoteObjectId> {
        let resolved = self
            .inner
            .execute(ResolveNodeParams {
                backend_node_id: Some(node),
                object_group: Some(FOCUS_WORLD.into()),
                execution_context_id: Some(context),
                ..Default::default()
            })
            .await
            .map_err(cdp)?;
        resolved
            .result
            .object
            .object_id
            .clone()
            .ok_or_else(|| BrowserError::Invalid("a focused node cannot be read".into()))
    }

    async fn call_on(
        &self,
        object: RemoteObjectId,
        function: &str,
        by_value: bool,
    ) -> Result<RemoteObject> {
        let mut call = CallFunctionOnParams::new(function);
        call.object_id = Some(object);
        call.object_group = Some(FOCUS_WORLD.into());
        call.return_by_value = Some(by_value);
        let answered = self.inner.execute(call).await.map_err(cdp)?;
        Ok(answered.result.result.clone())
    }

    /// `activeElement` of a document or shadow root.
    async fn active_element(&self, scope: RemoteObjectId) -> Result<Option<RemoteObjectId>> {
        let active = self.call_on(scope, ACTIVE_ELEMENT_JS, false).await?;
        Ok(active.object_id)
    }

    async fn press_locked(&self, spec: &str) -> Result<()> {
        let (mods, mod_keys, def) = keys::parse_chord(spec)?;
        let pressed = async {
            for (_, m) in &mod_keys {
                self.key_event(DispatchKeyEventType::RawKeyDown, m, mods, false)
                    .await?;
            }
            // Shortcut chords (Ctrl/Meta/Alt) carry no text.
            let text = mods & (keys::CTRL | keys::META | keys::ALT) == 0;
            let kind = if text && def.text.is_some() {
                DispatchKeyEventType::KeyDown
            } else {
                DispatchKeyEventType::RawKeyDown
            };
            self.key_event(kind, &def, mods, text).await?;
            self.key_event(DispatchKeyEventType::KeyUp, &def, mods, false)
                .await?;
            Ok::<(), BrowserError>(())
        }
        .await;
        if let Err(error) = pressed {
            // A failed chord must not leave a modifier held in the page.
            for (_, m) in mod_keys.iter().rev() {
                let _ = self
                    .key_event(DispatchKeyEventType::KeyUp, m, 0, false)
                    .await;
            }
            return Err(error);
        }
        for (_, m) in mod_keys.iter().rev() {
            self.key_event(DispatchKeyEventType::KeyUp, m, 0, false)
                .await?;
        }
        Ok(())
    }

    /// Press a key or chord (`Enter`, `Tab`, `Control+a`) on the focused element.
    pub async fn press(&self, spec: &str) -> Result<()> {
        self.admit(ActionKind::Press, None, Some(spec.to_string()), None)
            .await?;
        let _l = self.lane.lock().await;
        self.press_locked(spec).await
    }

    /// Type text one key event at a time into the focused element.
    pub async fn type_text(&self, text: &str) -> Result<()> {
        self.admit(
            ActionKind::TypeText,
            None,
            None,
            Some(format!("chars={}", text.chars().count())),
        )
        .await?;
        let _l = self.lane.lock().await;
        self.type_locked(text).await
    }

    async fn type_locked(&self, text: &str) -> Result<()> {
        for c in text.chars() {
            let d = keys::char_key(c);
            self.key_event(DispatchKeyEventType::KeyDown, &d, 0, true)
                .await?;
            self.key_event(DispatchKeyEventType::KeyUp, &d, 0, false)
                .await?;
        }
        Ok(())
    }

    /// Click the target to focus it, then type.
    pub async fn fill(&self, target: &Target, text: &str, clear: bool) -> Result<()> {
        self.admit(
            ActionKind::Fill,
            None,
            Some(describe(target)),
            Some(format!("chars={} clear={clear}", text.chars().count())),
        )
        .await?;
        let _l = self.lane.lock().await;
        self.fill_locked(target, text, clear).await
    }

    /// Caller holds the lane.
    async fn fill_locked(&self, target: &Target, text: &str, clear: bool) -> Result<()> {
        self.click_n(target, 1).await?;
        if clear {
            let sel_all = if cfg!(target_os = "macos") {
                "Meta+a"
            } else {
                "Control+a"
            };
            self.press_locked(sel_all).await?;
            self.press_locked("Backspace").await?;
        }
        self.type_locked(text).await
    }

    // ---- other actions -----------------------------------------------------

    /// Choose a `<select>` option by value/label. Native popups cannot be driven
    /// over CDP, so this sets the value and fires `input`/`change` (documented gap).
    pub async fn select_option(&self, target: &Target, value: &str) -> Result<()> {
        self.admit(
            ActionKind::Select,
            None,
            Some(describe(target)),
            Some(format!("value={value}")),
        )
        .await?;
        let _l = self.lane.lock().await;
        self.select_locked(target, value).await
    }

    /// Caller holds the lane.
    async fn select_locked(&self, target: &Target, value: &str) -> Result<()> {
        let sel = self
            .resolve(target)
            .await?
            .ok_or_else(|| BrowserError::Invalid("select needs an element".into()))?;
        let r = self
            .eval(&format!(
                "(()=>{{const e=document.querySelector({s});const w={v};\
                 const o=[...e.options].find(o=>o.value===w||o.label===w||o.text.trim()===w);if(!o)return 'nooption';\
                 e.value=o.value;e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));return 'ok'}})()",
                s = js(&sel),
                v = js(value)
            ))
            .await?;
        if r.as_str() == Some("ok") {
            Ok(())
        } else {
            Err(BrowserError::Invalid(format!(
                "'{sel}' has no option '{value}'"
            )))
        }
    }

    pub async fn upload(&self, target: &Target, file: &Path) -> Result<()> {
        self.admit(
            ActionKind::Upload,
            None,
            Some(describe(target)),
            Some(file.display().to_string()),
        )
        .await?;
        let _l = self.lane.lock().await;
        let file = file.canonicalize()?;
        if !file.is_file() {
            return Err(BrowserError::Invalid(
                "upload must be a regular file".into(),
            ));
        }
        if let Some(root) = &self.upload_root {
            if !file.starts_with(root.canonicalize()?) {
                return Err(BrowserError::Invalid(
                    "upload outside the configured upload root".into(),
                ));
            }
        }
        if std::fs::metadata(&file)?.len() > MAX_UPLOAD_BYTES {
            return Err(BrowserError::Invalid("upload exceeds 64 MiB".into()));
        }
        let sel = self
            .resolve(target)
            .await?
            .ok_or_else(|| BrowserError::Invalid("upload needs an element".into()))?;
        let el = self
            .inner
            .find_element(sel.as_str())
            .await
            .map_err(|_| BrowserError::NoElement(sel.clone()))?;
        let node = el.description().await.map_err(cdp)?;
        self.inner
            .execute(
                SetFileInputFilesParams::builder()
                    .file(file.to_string_lossy().to_string())
                    .backend_node_id(node.backend_node_id)
                    .build()
                    .map_err(BrowserError::Invalid)?,
            )
            .await
            .map_err(cdp)?;
        Ok(())
    }

    pub async fn wait_for(&self, selector: &str, timeout: Duration) -> Result<()> {
        self.wait_eval(
            &format!("!!document.querySelector({})", js(selector)),
            timeout,
        )
        .await
    }

    /// Poll a JS expression until truthy.
    pub async fn wait_eval(&self, expr: &str, timeout: Duration) -> Result<()> {
        self.admit(
            ActionKind::Eval,
            None,
            None,
            Some(expr.chars().take(2000).collect()),
        )
        .await?;
        let deadline = Instant::now() + timeout;
        loop {
            let v = self.eval_internal(expr).await?;
            if v.as_bool()
                .unwrap_or(!v.is_null() && v != Value::Bool(false))
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(BrowserError::Timeout(expr.to_string()));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn screenshot(&self) -> Result<Vec<u8>> {
        self.screenshot_with(ScreenshotOptions::default()).await
    }

    /// PNG screenshot of the viewport with options; `ScreenshotOptions::default()` matches
    /// [`BrowserPage::screenshot`].
    pub async fn screenshot_with(&self, options: ScreenshotOptions) -> Result<Vec<u8>> {
        let params = self.screenshot_params(&options).await?;
        self.inner.screenshot(params).await.map_err(cdp)
    }

    /// Build the CDP capture request for `options`. A scale without a clip captures the visual
    /// viewport (`Page.getLayoutMetrics`) at that scale, so the output is `scale` times its CSS size.
    async fn screenshot_params(&self, options: &ScreenshotOptions) -> Result<ScreenshotParams> {
        let mut params_builder = CaptureScreenshotParams::builder();
        match options.format {
            ScreenshotFormat::Png => {
                params_builder = params_builder.format(CaptureScreenshotFormat::Png);
            }
            ScreenshotFormat::Jpeg { quality } => {
                if !(1..=100).contains(&quality) {
                    return Err(BrowserError::Invalid(
                        "JPEG screenshot quality must be 1 to 100".into(),
                    ));
                }
                if options.omit_background {
                    return Err(BrowserError::Invalid(
                        "omit_background needs a PNG screenshot".into(),
                    ));
                }
                params_builder = params_builder
                    .format(CaptureScreenshotFormat::Jpeg)
                    .quality(i64::from(quality));
            }
        }
        let scale = match options.scale {
            None => None,
            Some(s) if s.is_finite() && s > 0.0 => Some(s),
            Some(_) => {
                return Err(BrowserError::Invalid(
                    "screenshot scale must be positive and finite".into(),
                ))
            }
        };
        if let Some(region) = &options.clip {
            region.validate()?;
        }
        let clip = match (options.clip, scale) {
            (None, None) => None,
            (region, scale) => {
                let (x, y, width, height) = match region {
                    Some(r) => (r.x, r.y, r.width, r.height),
                    None => {
                        let metrics = self.inner.layout_metrics().await.map_err(cdp)?;
                        let v = metrics.css_visual_viewport;
                        (v.page_x, v.page_y, v.client_width, v.client_height)
                    }
                };
                Some(Viewport {
                    x,
                    y,
                    width,
                    height,
                    scale: scale.unwrap_or(1.0),
                })
            }
        };
        if let Some(clip) = clip {
            params_builder = params_builder.clip(clip);
        }
        Ok(ScreenshotParams {
            cdp_params: params_builder.build(),
            full_page: None,
            omit_background: Some(options.omit_background),
        })
    }

    pub async fn screenshot_to(&self, path: &Path) -> Result<()> {
        tokio::fs::write(path, self.screenshot().await?).await?;
        Ok(())
    }

    /// How many console lines are errors or uncaught exceptions, counted without copying them.
    pub async fn console_error_count(&self) -> usize {
        self.console
            .lock()
            .await
            .iter()
            .filter(|l| matches!(l.level.as_str(), "error" | "exception"))
            .count()
    }

    pub async fn console(&self) -> Vec<ConsoleLine> {
        self.console.lock().await.clone()
    }

    pub async fn clear_console(&self) {
        self.console.lock().await.clear();
    }
}

/// Register the `Fetch.requestPaused` listener, then enable `Fetch` for every URL, in that
/// order so no request is paused without a listener. One short task per request: the network
/// policy first (its refusal is final), then the caller's hook when one is installed.
async fn start_intercept_pump(
    inner: &Page,
    page_id: &str,
    guard: &Arc<Guard>,
    sink: Arc<StdMutex<Vec<BlockedRequest>>>,
    stats: Arc<InterceptStats>,
    hook_slot: Arc<StdMutex<Option<RequestInterceptor>>>,
) -> Result<JoinHandle<()>> {
    let mut paused = inner
        .event_listener::<EventRequestPaused>()
        .await
        .map_err(cdp)?;
    let page = inner.clone();
    let g = guard.clone();
    let page_id = page_id.to_string();
    let pump = tokio::spawn(async move {
        use std::sync::atomic::Ordering::Relaxed;
        while let Some(e) = paused.next().await {
            let stats = stats.clone();
            stats.paused.fetch_add(1, Relaxed);
            let page = page.clone();
            let g = g.clone();
            let sink = sink.clone();
            let pid = page_id.clone();
            let hook_slot = hook_slot.clone();
            tokio::spawn(async move {
                let kind = format!("{:?}", e.resource_type);
                match g.check_request(&e.request.url, &kind).await {
                    Ok(()) => {
                        let hook = hook_slot.lock().unwrap().clone();
                        let decision = match hook {
                            None => InterceptDecision::Continue,
                            Some(hook) => {
                                match serde_json::to_value(&*e)
                                    .ok()
                                    .and_then(|v| InterceptedRequest::from_cdp_value(&v))
                                {
                                    Some(request) => {
                                        run_interceptor(&hook, request, INTERCEPTOR_TIMEOUT).await
                                    }
                                    None => InterceptDecision::Fail(InterceptFailure::Failed),
                                }
                            }
                        };
                        // A rewritten URL is a new request: the session policy checks it before it is sent.
                        let decision = match decision {
                            InterceptDecision::ContinueWith(o) => match o.url.clone() {
                                Some(url) if url != e.request.url => {
                                    match g.check_request(&url, &kind).await {
                                        Ok(()) => InterceptDecision::ContinueWith(o),
                                        Err(_) => InterceptDecision::Fail(
                                            InterceptFailure::BlockedByClient,
                                        ),
                                    }
                                }
                                _ => InterceptDecision::ContinueWith(o),
                            },
                            other => other,
                        };
                        let hook_failed = matches!(decision, InterceptDecision::Fail(_));
                        let (counter, result) = match command_for(e.request_id.clone(), decision) {
                            PausedCommand::Continue(p) => {
                                (&stats.continued, page.execute(p).await.map(|_| ()))
                            }
                            PausedCommand::Fulfill(p) => {
                                (&stats.fulfilled, page.execute(p).await.map(|_| ()))
                            }
                            PausedCommand::Fail(p) => {
                                (&stats.refused, page.execute(p).await.map(|_| ()))
                            }
                        };
                        match result {
                            Ok(()) => {
                                counter.fetch_add(1, Relaxed);
                                if hook_failed {
                                    let mut b = sink.lock().unwrap();
                                    if b.len() < 500 {
                                        b.push(BlockedRequest {
                                            url: e.request.url.clone(),
                                            reason: "failed by the request interceptor".into(),
                                        });
                                    }
                                }
                            }
                            Err(error) => {
                                stats.errors.fetch_add(1, Relaxed);
                                *stats.last_error.lock().unwrap() = Some(error.to_string());
                            }
                        }
                    }
                    Err(reason) => {
                        let _ = page
                            .execute(FailRequestParams::new(
                                e.request_id.clone(),
                                ErrorReason::BlockedByClient,
                            ))
                            .await;
                        stats.refused.fetch_add(1, Relaxed);
                        g.denied_network(Some(&pid), &kind, &reason);
                        let mut b = sink.lock().unwrap();
                        if b.len() < 500 {
                            b.push(BlockedRequest {
                                url: e.request.url.clone(),
                                reason: reason.to_string(),
                            });
                        }
                    }
                }
            });
        }
    });
    let en = FetchEnableParams {
        patterns: Some(vec![RequestPattern {
            url_pattern: Some("*".into()),
            resource_type: None,
            request_stage: None,
        }]),
        ..Default::default()
    };
    if let Err(e) = inner.execute(en).await {
        pump.abort();
        return Err(cdp(e));
    }
    Ok(pump)
}

async fn push_capped(sink: &Arc<Mutex<Vec<ConsoleLine>>>, line: ConsoleLine) {
    let mut g = sink.lock().await;
    if g.len() >= MAX_CONSOLE_LINES {
        g.remove(0);
    }
    g.push(line);
}

/// Keys that move, submit or modify and never change the focused field's value.
fn keeps_field(key: &str) -> bool {
    matches!(
        key,
        "Shift"
            | "Control"
            | "Alt"
            | "Meta"
            | "Tab"
            | "Enter"
            | "Escape"
            | "ArrowLeft"
            | "ArrowUp"
            | "ArrowRight"
            | "ArrowDown"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
    )
}

/// One part of sending a key event.
#[derive(Debug, PartialEq)]
enum KeyStep {
    /// Refuse unless the element that has focus now may be written into.
    CheckFocus,
    /// Send the event, with the key's text or without it.
    Event(DispatchKeyEventType, bool),
}

/// How a key event is sent. In a consented session a key that writes text goes as two events: the
/// key going down without text, which runs the page's `keydown` handlers, then, after the focus is
/// checked again, the text. So a `keydown` handler that moves the focus to a password field gets
/// nothing typed into it. Chrome still drops the text when the handler cancels the key.
///
/// Limit: DevTools has no step that checks the focus and writes at once. The page's `keypress` or
/// `beforeinput` handlers, or a timer, can still move the focus between the second check and the
/// write. A key that edits without text (`Backspace`, `Delete`, a paste chord) acts in the same
/// event as its `keydown` handlers, so those handlers can redirect it. The next key is checked
/// again, but a page that moves the focus back after each write can do this on every key.
fn key_steps(
    kind: DispatchKeyEventType,
    key: &str,
    with_text: bool,
    consented: bool,
) -> Vec<KeyStep> {
    use KeyStep::{CheckFocus, Event};
    match kind {
        // A tab or a return inside `type_text` goes as one event: its `keydown` may move the focus,
        // and no text of the owner's follows it.
        DispatchKeyEventType::KeyDown
            if consented && with_text && !keeps_field(key) && !matches!(key, "\t" | "\r") =>
        {
            vec![
                CheckFocus,
                Event(DispatchKeyEventType::RawKeyDown, false),
                CheckFocus,
                Event(DispatchKeyEventType::Char, true),
            ]
        }
        DispatchKeyEventType::KeyDown | DispatchKeyEventType::RawKeyDown => {
            vec![CheckFocus, Event(kind, with_text)]
        }
        _ => vec![Event(kind, with_text)],
    }
}

/// Name of the isolated world, and of the object group, of the password field check.
const FOCUS_WORLD: &str = "rightkit-focus-check";

/// The prototype's getter: a page element named `activeElement` shadows the document's property.
const ACTIVE_ELEMENT_JS: &str = "function(){\
    const owner=this instanceof ShadowRoot?ShadowRoot.prototype:Document.prototype;\
    return Object.getOwnPropertyDescriptor(owner,'activeElement').get.call(this)}";

const IS_PASSWORD_FIELD_JS: &str = "function(){return this.localName==='input'&&\
    (this.type==='password'||/password/i.test(this.getAttribute('autocomplete')||''))}";

fn describe(t: &Target) -> String {
    match t {
        Target::Ref(r) => format!("ref:{r}"),
        Target::Selector(s) => format!("css:{s}"),
        Target::Point(x, y) => format!("point:{x},{y}"),
    }
}

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

const OBSERVE_JS_TEMPLATE: &str = r#"(() => {
  const esc = globalThis.CSS?.escape || (v => String(v).replace(/[^a-zA-Z0-9_-]/g, '\\$&'));
  const unique = c => { if (!c) return null; try { return document.querySelectorAll(c).length === 1 ? c : null; } catch (_) { return null; } };
  const selectorFor = el => {
    if (el.id) { const s = unique('#' + esc(el.id)); if (s) return s; }
    for (const a of ['data-testid', 'name', 'aria-label']) {
      const v = el.getAttribute(a);
      if (v) { const s = unique(el.tagName.toLowerCase() + '[' + a + '="' + esc(v) + '"]'); if (s) return s; }
    }
    const parts = [];
    for (let n = el; n && n.nodeType === 1; n = n.parentElement) {
      let p = n.tagName.toLowerCase();
      const sib = n.parentElement ? [...n.parentElement.children].filter(x => x.tagName === n.tagName) : [];
      if (sib.length > 1) p += ':nth-of-type(' + (sib.indexOf(n) + 1) + ')';
      parts.unshift(p);
      const c = parts.join(' > ');
      if (unique(c)) return c;
    }
    return '';
  };
  const sel = 'a[href],button,input,select,textarea,[role],[tabindex],[contenteditable="true"],[onclick]';
  return [...document.querySelectorAll(sel)].slice(0, 300).map(el => {
    const r = el.getBoundingClientRect();
    const ac = (el.getAttribute('autocomplete') || '').trim().toLowerCase();
    const sensitive = (el instanceof HTMLInputElement && el.type.toLowerCase() === 'password') || ac === 'current-password' || ac === 'new-password';
    const visible = (() => {
      for (let n = el; n && n.nodeType === 1; n = n.parentElement) {
        const s = getComputedStyle(n);
        if (n.hidden || n.getAttribute('aria-hidden') === 'true' || s.visibility === 'hidden' || s.display === 'none' || s.opacity === '0') return false;
      }
      return r.width > 0 && r.height > 0;
    })();
    return {
      role: __ROLE__,
      name: (el.getAttribute('aria-label') || el.innerText || (sensitive ? '' : el.value) || el.getAttribute('placeholder') || '').trim().slice(0, 160),
      tag: el.tagName.toLowerCase(), selector: selectorFor(el), visible,
      disabled: !!el.disabled || el.getAttribute('aria-disabled') === 'true', sensitive,
      bounds: {x: r.x, y: r.y, width: r.width, height: r.height}
    };
  });
})()"#;

/// The role of `el`, exactly as `observe` reports it: the `role` attribute, else the tag's implied role, else
/// the tag name. The ref check evaluates this same text, so the two cannot disagree.
const ROLE_EXPR: &str = "el.getAttribute('role') || ({A:'link',BUTTON:'button',INPUT:'textbox',SELECT:'combobox',TEXTAREA:'textbox'}[el.tagName] || el.tagName.toLowerCase())";

fn observe_js() -> String {
    OBSERVE_JS_TEMPLATE.replace("__ROLE__", ROLE_EXPR)
}

/// Reads the one element a ref's selector matches: its tag, role and name, as `observe` computes them.
/// `null` when the selector no longer matches exactly one element.
const ELEMENT_IDENTITY_JS: &str = r#"(()=>{const l=document.querySelectorAll(__SELECTOR__);if(l.length!==1)return null;const el=l[0];
const sensitive=(el instanceof HTMLInputElement&&el.type.toLowerCase()==='password')||/^(current|new)-password$/.test((el.getAttribute('autocomplete')||'').trim().toLowerCase());
return {tag:el.tagName.toLowerCase(),role:__ROLE__,name:(el.getAttribute('aria-label')||el.innerText||(sensitive?'':el.value)||el.getAttribute('placeholder')||'').trim().slice(0,160)}})()"#;

/// The `http` or `https` origin of `url` (scheme, host, non-default port; lower case; no userinfo, path,
/// query or fragment), or `None` for any other kind of address.
#[cfg(feature = "secret-fill")]
fn origin_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

/// True for an `<input>` that is a password or a card field: `type=password`, or an `autocomplete`
/// token of `current-password`, `new-password` or starting `cc-`. Takes the selector as a JS string literal.
#[cfg(feature = "secret-fill")]
const CREDENTIAL_FIELD_JS: &str = r#"(()=>{const e=document.querySelector(__SELECTOR__);
if(!e||e.tagName!=='INPUT')return false;
if((e.type||'').toLowerCase()==='password')return true;
return (e.getAttribute('autocomplete')||'').toLowerCase().split(/\s+/).some(t=>t==='current-password'||t==='new-password'||t.startsWith('cc-'))})()"#;

#[cfg(feature = "secret-fill")]
impl BrowserPage {
    /// Type a secret into a password or card field of this page (feature `secret-fill`; works on every
    /// platform the crate runs on, Linux included).
    ///
    /// Refused, with nothing typed, unless: `claimed_origin` is an `http` or `https` address whose origin
    /// equals the origin of the page's own current address (the page is asked, never the caller's word
    /// about it), and `target` resolves to one `<input>` that is `type=password` or has an `autocomplete`
    /// of `current-password`, `new-password` or `cc-*`. The audit record carries only the character count
    /// (as for `fill`). The secret is a [`rightkit_crypto::Secret`], wiped when dropped; it is typed one
    /// key event at a time, and the per-key event descriptors this makes are not wiped (a limit).
    /// In a consented real-profile session a password field is refused here too (`Denied`): passwords
    /// there come from the browser's own password manager.
    pub async fn fill_secret(
        &self,
        target: &Target,
        secret: &rightkit_crypto::Secret,
        claimed_origin: &str,
        clear: bool,
    ) -> Result<()> {
        let claimed = origin_of(claimed_origin).ok_or_else(|| {
            BrowserError::Invalid("the claimed origin is not an http or https address".into())
        })?;
        let actual = origin_of(&self.url().await)
            .ok_or_else(|| BrowserError::Denied("the page has no http or https origin".into()))?;
        if claimed != actual {
            return Err(BrowserError::Denied(
                "the page origin is not the claimed origin".into(),
            ));
        }
        self.fill_secret_checked(target, secret, clear).await
    }

    /// The part of a typed fill that comes after the caller's address checks: admission, the
    /// credential-field check and the typing. Callers have already bound the page.
    async fn fill_secret_checked(
        &self,
        target: &Target,
        secret: &rightkit_crypto::Secret,
        clear: bool,
    ) -> Result<()> {
        // A selector is matched again after the approval wait, so it can reach another origin's field.
        if matches!(target, Target::Selector(_)) {
            return Err(BrowserError::Denied(
                "fill_secret takes a ref, not a selector".into(),
            ));
        }
        let text = std::str::from_utf8(secret.expose())
            .map_err(|_| BrowserError::Invalid("the secret is not text".into()))?;
        self.admit(
            ActionKind::Fill,
            None,
            Some(describe(target)),
            Some(format!(
                "chars={} clear={clear} secret",
                text.chars().count()
            )),
        )
        .await?;
        let _l = self.lane.lock().await;
        let selector = self
            .resolve(target)
            .await?
            .ok_or_else(|| BrowserError::Invalid("fill_secret needs an element".into()))?;
        let is_credential = self
            .eval_internal(&CREDENTIAL_FIELD_JS.replace("__SELECTOR__", &js(&selector)))
            .await?;
        if is_credential.as_bool() != Some(true) {
            return Err(BrowserError::Denied(
                "the field is not a password or card field".into(),
            ));
        }
        self.fill_locked(target, text, clear).await
    }
}

/// True when `path` (as a URL parser normalised it) is `prefix` or below it at a segment boundary.
/// A percent-encoding, a backslash, an empty segment and a dot segment never match, so an encoded
/// `..` cannot climb out of the prefix.
#[cfg(feature = "secret-fill")]
fn path_within_prefix(prefix: &str, path: &str) -> bool {
    if !path.starts_with('/') || path.contains(['%', '\\']) {
        return false;
    }
    if path.len() > 1
        && path[1..]
            .trim_end_matches('/')
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return false;
    }
    let prefix = if prefix.len() > 1 {
        prefix.trim_end_matches('/')
    } else {
        prefix
    };
    prefix == "/"
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The submit address of the form that owns a field, as the browser resolves it: `null` when the field
/// has no form or any control of the form carries its own `formaction` (a second destination the
/// caller did not bind), otherwise `[protocol, hostname, port, pathname]`.
#[cfg(feature = "secret-fill")]
const FORM_ACTION_JS: &str = r#"(()=>{const e=document.querySelector(__SELECTOR__);
if(!e||!e.form||e.form.querySelector('[formaction]'))return null;
try{const a=e.form.getAttribute('action');
const u=new URL(a===null||a===''?document.URL:a,document.baseURI);
return [u.protocol,u.hostname,u.port,u.pathname]}catch(_){return null}})()"#;

#[cfg(feature = "secret-fill")]
impl BrowserPage {
    /// The navigation revision of this page: the epoch an [`Observation`] reports, which advances when
    /// the document is replaced. A fill bound to an earlier revision is refused.
    pub fn navigation_revision(&self) -> u64 {
        self.obs.lock().map_or(u64::MAX, |o| o.epoch)
    }

    /// [`Self::fill_secret`] bound to the page, the form and the revision the vault verified, not only
    /// to an origin (Prana VLT-2). Each of `page` and `form_action` is `(host, port, path prefix)`, the
    /// shape of the vault's `Destination`. Refused, with nothing typed, unless all of these hold at
    /// the moment of the call:
    ///
    /// * `revision` equals [`Self::navigation_revision`], so the page was not replaced since the
    ///   request was made (`StaleRef`);
    /// * the page's own address is `https`, on exactly `page`'s host and port, with a path inside its
    ///   prefix (`Denied`, "origin");
    /// * the field belongs to a form whose resolved submit address is `https`, on exactly
    ///   `form_action`'s host and port, inside its path prefix, and no control of the form has its
    ///   own `formaction` (`Denied`, "origin");
    /// * the field is a password or card field and the ref is current, as for [`Self::fill_secret`].
    ///
    /// A field in another frame is never reached: refs resolve in the main document only.
    pub async fn fill_secret_bound(
        &self,
        target: &Target,
        secret: &rightkit_crypto::Secret,
        page: (&str, u16, &str),
        form_action: (&str, u16, &str),
        revision: u64,
        clear: bool,
    ) -> Result<()> {
        if self.navigation_revision() != revision {
            return Err(BrowserError::StaleRef(
                "the page was replaced since the request was made".into(),
            ));
        }
        let current = url::Url::parse(&self.url().await)
            .map_err(|_| BrowserError::Denied("the page has no https origin".into()))?;
        let page_ok = current.scheme() == "https"
            && current.host_str() == Some(page.0)
            && current.port_or_known_default() == Some(page.1)
            && path_within_prefix(page.2, current.path());
        if !page_ok {
            return Err(BrowserError::Denied(
                "the page origin is not the bound origin".into(),
            ));
        }
        let selector = {
            let _l = self.lane.lock().await;
            self.resolve(target)
                .await?
                .ok_or_else(|| BrowserError::Invalid("fill_secret needs an element".into()))?
        };
        let form = self
            .eval_internal(&FORM_ACTION_JS.replace("__SELECTOR__", &js(&selector)))
            .await?;
        let form_ok = form.as_array().is_some_and(|parts| {
            let part = |i: usize| parts.get(i).and_then(Value::as_str).unwrap_or_default();
            let port = if part(2).is_empty() {
                Some(443)
            } else {
                part(2).parse::<u16>().ok()
            };
            parts.len() == 4
                && part(0) == "https:"
                && part(1) == form_action.0
                && port == Some(form_action.1)
                && path_within_prefix(form_action.2, part(3))
        });
        if !form_ok {
            return Err(BrowserError::Denied(
                "the form's submit origin is not the bound origin".into(),
            ));
        }
        self.fill_secret_checked(target, secret, clear).await
    }
}

#[cfg(test)]
mod key_step_tests {
    use super::*;

    #[test]
    fn a_consented_session_checks_the_focus_between_keydown_and_the_text() {
        use DispatchKeyEventType::{Char, KeyDown, KeyUp, RawKeyDown};
        use KeyStep::{CheckFocus, Event};
        assert_eq!(
            key_steps(KeyDown, "a", true, true),
            [
                CheckFocus,
                Event(RawKeyDown, false),
                CheckFocus,
                Event(Char, true)
            ]
        );
        // Outside a consented session, and for keys that write no text, one event as before.
        assert_eq!(
            key_steps(KeyDown, "a", true, false),
            [CheckFocus, Event(KeyDown, true)]
        );
        assert_eq!(
            key_steps(KeyDown, "Enter", true, true),
            [CheckFocus, Event(KeyDown, true)]
        );
        assert_eq!(
            key_steps(KeyDown, "\t", true, true),
            [CheckFocus, Event(KeyDown, true)]
        );
        assert_eq!(
            key_steps(RawKeyDown, "Backspace", false, true),
            [CheckFocus, Event(RawKeyDown, false)]
        );
        assert_eq!(key_steps(KeyUp, "a", false, true), [Event(KeyUp, false)]);
    }
}

#[cfg(all(test, feature = "secret-fill"))]
mod origin_tests {
    use super::origin_of;

    #[test]
    fn the_origin_is_the_one_the_page_has() {
        for (url, origin) in [
            (
                "HTTPS://User:pw@Good.example:443/a",
                Some("https://good.example"),
            ),
            ("http://good.example:8080", Some("http://good.example:8080")),
            (
                "https://evil.example\\@good.example/",
                Some("https://evil.example"),
            ),
            ("file:///a", None),
        ] {
            assert_eq!(origin_of(url).as_deref(), origin, "{url}");
        }
    }
}
