//! The `BrowserWorkspaceServices` trait contract, the fragment-owned
//! annotation/control state, and the production daemon adapter that
//! implements the trait against `CollaborationCtx`.
//!
//! Lane discipline (D3 — shared browser workspace), preserved verbatim from
//! the pre-decomposition monolith:
//!
//! - This module owns the trait Agent 4 implements. The fragment itself
//!   holds the per-engine-session annotation store and the route
//!   handlers; the trait carries the `BrowserStore`, host policy, action
//!   log, pause flag, viewport, capability gate, and the
//!   dispatch seam into the live agent. Agent 4's implementation is what
//!   reaches into `LiveSession::browser_*`, not this file.
//!
//! - Security boundaries preserved by the fragment's contract (Agent 4's
//!   implementation MUST honor these when wiring the trait impls):
//!     * SSRF guard (`rightkit_agent_coding_tools::browser_fetch::ssrf_guard_reject_reason`)
//!       runs before any navigation. Host policy is additive on top.
//!     * Browser capability gate runs before any state mutation.
//!     * Page text and console output are wrapped via
//!       `rightkit_agent_coding_tools::browser_fetch::wrap_untrusted_web_text`.
//!     * Browser profiles are ephemeral by default; a session reuses the
//!       user's sign-ins only under a consent receipt (granted by the host).
//!     * Page text is bounded by `MAX_TEXT_BYTES`, screenshots by
//!       `MAX_SCREENSHOT_BYTES`, console by the engine's own 500-line cap.
//!     * Action log, host policy, pause and viewport state all
//!       live with the session and are dropped with it.

use axum::Router;
use rightkit_agent_coding_tools::browser::{
    set_store_paused, BrowserNavigationTrustV1, BrowserNetworkDecisionV1, BrowserObservationV1,
    BrowserStore,
};
use rightkit_agent_policy::PermissionMode;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Mutex;

use crate::api::CollaborationCtx;

use super::policy::browser_capability_verdict;
use super::types::{
    BrowserActionEntry, CapabilityKind, CapabilityVerdict, ConsoleLineView, HostPolicyDecision,
    StoredAnnotation, ViewportInfo, BROWSER_SESSION_NOT_FOUND,
};

/// Re-exported for callers that want the browser session type without
/// depending on `rightkit_agent_coding_tools` directly.
pub use rightkit_agent_coding_tools::browser::BrowserSession;

/// A shared store holds its sessions type-erased; this is the browser session an entry holds.
pub(super) fn browser_session_of(
    entry: &Arc<dyn std::any::Any + Send + Sync>,
) -> Option<Arc<BrowserSession>> {
    Arc::clone(entry).downcast::<BrowserSession>().ok()
}

/// Injection seam the route handlers call. Agent 4 implements this against
/// `LiveSession` and the central `PermissionEngine`. Every method is invoked
/// while the appropriate session-scoped mutex is held by the fragment; the
/// impl MUST NOT block awaiting a session mutex the daemon already holds.
///
/// The fragment treats the session id as opaque — Agent 4's impl resolves it
/// to `LiveSession` internally. The fragment never imports `LiveSession`.
pub trait BrowserWorkspaceServices: Send + Sync + 'static {
    /// Capability gate. MUST mirror the workspace's `Browser` permission
    /// decision from `rightkit_agent_policy::PermissionEngine`. Returning
    /// `allowed = false` short-circuits every state mutation.
    fn capability_gate(&self, session_id: &str) -> CapabilityVerdict;

    /// Gate for the operator's stop controls (pause, resume, take control, release control,
    /// host policy). They must work in every permission mode, `Ask` included, because that is
    /// the default mode in which the agent most needs stopping (contract R19, D22). Only a
    /// missing session or a locked workspace refuses them.
    fn stop_control_gate(&self, session_id: &str) -> CapabilityVerdict {
        self.capability_gate(session_id)
    }

    /// Per-session browser store. Fragment holds the `Arc<BrowserStore>` only
    /// for the duration of a single handler — Agent 4's impl can clone a fresh
    /// `Arc` from `LiveSession::browser_sessions` on demand.
    fn browser_store(&self, session_id: &str) -> Option<BrowserStore>;

    /// Per-session host policy. Fragment borrows the policy via an
    /// `async fn` because `LiveSession::browser_host_policy` is a `Mutex`;
    /// the impl acquires it, returns a snapshot, and the fragment acts on the
    /// snapshot. `Allow`/`Ask` short-circuit only `Block`. `None` = no opinion.
    fn host_policy_decision(&self, session_id: &str, url: &str) -> Option<HostPolicyDecision>;

    /// Per-session action log length. Used to advertise `actionLogLen` in the
    /// workspace summary; the fragment never reads the log directly.
    fn action_log_len(&self, session_id: &str) -> usize;

    /// Per-session pause flag. When `true`, navigation/click/type/press are
    /// refused with `409 browser_paused`. The fragment calls this to gate
    /// state-mutating actions.
    fn is_paused(&self, session_id: &str) -> bool;

    /// Per-session viewport. The fragment reads this to enrich summaries and
    /// overwrites it from `post /viewport`.
    fn viewport(&self, session_id: &str) -> Option<ViewportInfo>;

    /// Append an action log entry. Fragment calls this for every successful
    /// state mutation; Agent 4's impl respects the per-session cap.
    fn push_action(&self, session_id: &str, entry: BrowserActionEntry);

    fn action_log(&self, _session_id: &str) -> Vec<BrowserActionEntry> {
        Vec::new()
    }

    /// Pause transition. Implementations must also push the transition into
    /// every live browser session: click/type/press are agent MCP tool calls
    /// that never pass through this fragment, so the session-level gate is
    /// what actually stops them.
    fn set_paused(
        &self,
        _session_id: &str,
        _paused: bool,
    ) -> impl std::future::Future<Output = ()> + Send {
        async {}
    }

    fn set_viewport(&self, _session_id: &str, _viewport: ViewportInfo) {}

    fn zoom(&self, _session_id: &str) -> Option<f64> {
        None
    }

    fn set_zoom(&self, _session_id: &str, _zoom: f64) {}

    fn host_policy_snapshot(&self, _session_id: &str) -> Vec<(String, HostPolicyDecision)> {
        Vec::new()
    }

    fn set_host_policy(&self, _session_id: &str, _host: String, _decision: HostPolicyDecision) {}

    fn navigation_trust(&self, _session_id: &str) -> BrowserNavigationTrustV1 {
        BrowserNavigationTrustV1::default()
    }

    fn set_navigation_trust(&self, _session_id: &str, _trust: BrowserNavigationTrustV1) {}

    /// Open a Chrome session and store it under `browser_store(session_id)`.
    /// Returns the new browser session id. The fragment does not hold the
    /// Chrome lifecycle — Agent 4's impl does.
    fn open_browser_session(
        &self,
        session_id: &str,
        url: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> + Send;

    /// Close a previously-opened browser session. Returns the removed id on
    /// success or `Err` if the session was not found.
    fn close_browser_session(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;

    /// Atomic action seams return observation captured before browser action
    /// lane release. Every adapter must implement the underlying same-session
    /// action+observation operation; no mutate-then-observe fallback exists.
    fn navigate_browser_session_with_observation(
        &self,
        session_id: &str,
        browser_session_id: &str,
        url: &str,
    ) -> impl std::future::Future<Output = Result<BrowserObservationV1, String>> + Send;

    fn reload_browser_session_with_observation(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> impl std::future::Future<Output = Result<BrowserObservationV1, String>> + Send;

    fn navigate_browser_history_with_observation(
        &self,
        session_id: &str,
        browser_session_id: &str,
        forward: bool,
    ) -> impl std::future::Future<Output = Result<BrowserObservationV1, String>> + Send;

    fn apply_viewport(
        &self,
        session_id: &str,
        viewport: &ViewportInfo,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;

    fn apply_zoom(
        &self,
        session_id: &str,
        zoom: f64,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;

    fn browser_session_url(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> + Send;

    /// Take a PNG screenshot. Returned bytes MUST be capped at
    /// `MAX_SCREENSHOT_BYTES`. Agent 4's impl returns the raw bytes; the
    /// fragment base64-encodes + wraps before responding.
    fn screenshot_browser_session(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, String>> + Send;

    /// Read console lines from the browser session. Returned slice MUST be
    /// bounded by the engine's own 500-line page cap. Fragment filters by level before
    /// responding.
    fn console_lines(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<ConsoleLineView>, String>> + Send;

    /// Send seam — Agent 4 publishes the annotation through the live conduit
    /// so the running agent picks it up exactly like a user message. Returns
    /// the timestamp the agent's transcript accepted it at.
    fn dispatch_annotation(
        &self,
        session_id: &str,
        annotation: StoredAnnotation,
    ) -> impl std::future::Future<Output = Result<u64, String>> + Send;
}

// =============================================================================
// Annotation store owned by the fragment (not the daemon)
// =============================================================================

type AnnotationStore = Arc<Mutex<HashMap<String, Vec<StoredAnnotation>>>>;

/// Owned by the fragment; lives for the duration of the workspace. Agent 4
/// shares the same `Arc` between the HTTP router and any test harness.
#[derive(Clone, Default)]
pub struct BrowserWorkspaceState {
    annotations: AnnotationStore,
    /// Serialize multi-browser control transitions across cloned route state.
    /// Per-browser action lanes protect individual sessions; this workspace
    /// lane keeps take/release operations atomic across their browser set.
    control_transition: Arc<Mutex<()>>,
}

impl BrowserWorkspaceState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn annotations(&self) -> AnnotationStore {
        Arc::clone(&self.annotations)
    }

    pub(crate) fn control_transition_lock(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.control_transition)
    }
}

#[derive(Default)]
struct DaemonBrowserOperatorState {
    paused: HashSet<String>,
    actions: HashMap<String, Vec<BrowserActionEntry>>,
    host_policy: HashMap<String, HashMap<String, HostPolicyDecision>>,
    navigation_trust: HashMap<String, BrowserNavigationTrustV1>,
    viewports: HashMap<String, ViewportInfo>,
    zoom: HashMap<String, f64>,
}

impl DaemonBrowserOperatorState {
    fn forget(&mut self, session_id: &str) {
        self.paused.remove(session_id);
        self.actions.remove(session_id);
        self.host_policy.remove(session_id);
        self.navigation_trust.remove(session_id);
        self.viewports.remove(session_id);
        self.zoom.remove(session_id);
    }
}

/// The operator state and annotation store the daemon's routes share, so a
/// deleted session's entries can be dropped from both.
struct SharedBrowserWorkspace {
    state: BrowserWorkspaceState,
    operator: Arc<StdMutex<DaemonBrowserOperatorState>>,
}

fn shared_browser_workspace() -> &'static SharedBrowserWorkspace {
    static SHARED: std::sync::OnceLock<SharedBrowserWorkspace> = std::sync::OnceLock::new();
    SHARED.get_or_init(|| SharedBrowserWorkspace {
        state: BrowserWorkspaceState::new(),
        operator: Arc::new(StdMutex::new(DaemonBrowserOperatorState::default())),
    })
}

/// Drops the browser workspace state kept for an engine session that was deleted.
pub async fn forget_browser_session(session_id: &str) {
    let shared = shared_browser_workspace();
    shared
        .operator
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .forget(session_id);
    shared.state.annotations().lock().await.remove(session_id);
}

/// Production adapter joining the visible pane to the exact BrowserStore used
/// by agent tools in each live session.
#[derive(Clone)]
pub struct DaemonBrowserWorkspaceServices {
    daemon: CollaborationCtx,
    operator: Arc<StdMutex<DaemonBrowserOperatorState>>,
}

impl DaemonBrowserWorkspaceServices {
    #[cfg(test)]
    pub fn new(daemon: CollaborationCtx) -> Self {
        Self {
            daemon,
            operator: Arc::new(StdMutex::new(DaemonBrowserOperatorState::default())),
        }
    }

    fn shared(daemon: CollaborationCtx) -> Self {
        Self {
            daemon,
            operator: Arc::clone(&shared_browser_workspace().operator),
        }
    }

    fn with_operator<R>(&self, f: impl FnOnce(&DaemonBrowserOperatorState) -> R) -> R {
        let guard = self
            .operator
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&guard)
    }

    fn with_operator_mut<R>(&self, f: impl FnOnce(&mut DaemonBrowserOperatorState) -> R) -> R {
        let mut guard = self
            .operator
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut guard)
    }

    async fn browser_session(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> Result<Arc<BrowserSession>, String> {
        let store = self
            .browser_store(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let browser = store
            .lock()
            .await
            .get(browser_session_id)
            .and_then(browser_session_of)
            .ok_or_else(|| format!("{BROWSER_SESSION_NOT_FOUND}{browser_session_id}"))?;
        Ok(browser)
    }
}

impl BrowserWorkspaceServices for DaemonBrowserWorkspaceServices {
    fn stop_control_gate(&self, session_id: &str) -> CapabilityVerdict {
        match self.daemon.get_session(session_id) {
            None => CapabilityVerdict {
                allowed: false,
                reason: "session not found".to_string(),
                kind: CapabilityKind::SessionMissing,
            },
            Some(session)
                if session.workspace_trust == rightkit_agent_policy::WorkspaceTrust::Locked =>
            {
                CapabilityVerdict {
                    allowed: false,
                    reason: "workspace is locked".to_string(),
                    kind: CapabilityKind::Denied,
                }
            }
            Some(_) => CapabilityVerdict {
                allowed: true,
                reason: "operator stop control".to_string(),
                kind: CapabilityKind::Allowed,
            },
        }
    }

    fn capability_gate(&self, session_id: &str) -> CapabilityVerdict {
        match self.daemon.get_session(session_id) {
            None => CapabilityVerdict {
                allowed: false,
                reason: "session not found".to_string(),
                kind: CapabilityKind::SessionMissing,
            },
            Some(session)
                if session.workspace_trust == rightkit_agent_policy::WorkspaceTrust::Locked =>
            {
                CapabilityVerdict {
                    allowed: false,
                    reason: "workspace is locked".to_string(),
                    kind: CapabilityKind::Denied,
                }
            }
            Some(session) => {
                // The visible pane and the agent tools share the Browser
                // capability boundary. Trust proves the session is real; the
                // live permission sender proves this request is currently
                // allowed. Do not let a workspace route bypass AutoSafe/Ask.
                let mode = session
                    .permission_mode_tx
                    .as_ref()
                    .map(|sender| *sender.borrow())
                    .unwrap_or(PermissionMode::Ask);
                browser_capability_verdict(mode, session.workspace_trust)
            }
        }
    }

    fn browser_store(&self, session_id: &str) -> Option<BrowserStore> {
        self.daemon
            .get_session(session_id)
            .map(|session| Arc::clone(&session.browser_sessions))
    }

    fn host_policy_decision(&self, session_id: &str, url: &str) -> Option<HostPolicyDecision> {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))?;
        self.with_operator(|state| {
            state
                .host_policy
                .get(session_id)
                .and_then(|policy| policy.get(&host))
                .copied()
        })
    }

    fn action_log_len(&self, session_id: &str) -> usize {
        self.with_operator(|state| state.actions.get(session_id).map(Vec::len).unwrap_or(0))
    }

    fn action_log(&self, session_id: &str) -> Vec<BrowserActionEntry> {
        self.with_operator(|state| state.actions.get(session_id).cloned().unwrap_or_default())
    }

    fn is_paused(&self, session_id: &str) -> bool {
        self.with_operator(|state| state.paused.contains(session_id))
    }

    async fn set_paused(&self, session_id: &str, paused: bool) {
        self.with_operator_mut(|state| {
            if paused {
                state.paused.insert(session_id.to_string());
            } else {
                state.paused.remove(session_id);
            }
        });
        // Without this propagation `pause` would mute only the four workspace
        // navigation routes and leave the agent free to keep acting on the
        // page over `browser_act`. The session gate (and the human lease, when
        // take-control is involved) is what the agent path actually checks.
        if let Some(store) = self.browser_store(session_id) {
            set_store_paused(&store, paused);
            let browsers: Vec<_> = store
                .lock()
                .await
                .values()
                .filter_map(browser_session_of)
                .collect();
            for browser in browsers {
                browser.set_operator_paused(paused);
            }
        }
    }

    fn viewport(&self, session_id: &str) -> Option<ViewportInfo> {
        self.with_operator(|state| state.viewports.get(session_id).cloned())
    }

    fn set_viewport(&self, session_id: &str, viewport: ViewportInfo) {
        self.with_operator_mut(|state| {
            state.viewports.insert(session_id.to_string(), viewport);
        });
    }

    fn zoom(&self, session_id: &str) -> Option<f64> {
        self.with_operator(|state| state.zoom.get(session_id).copied())
    }

    fn set_zoom(&self, session_id: &str, zoom: f64) {
        self.with_operator_mut(|state| {
            state.zoom.insert(session_id.to_string(), zoom);
        });
    }

    fn host_policy_snapshot(&self, session_id: &str) -> Vec<(String, HostPolicyDecision)> {
        self.with_operator(|state| {
            state
                .host_policy
                .get(session_id)
                .map(|policy| {
                    policy
                        .iter()
                        .map(|(host, decision)| (host.clone(), *decision))
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    fn set_host_policy(&self, session_id: &str, host: String, decision: HostPolicyDecision) {
        self.with_operator_mut(|state| {
            state
                .host_policy
                .entry(session_id.to_string())
                .or_default()
                .insert(host, decision);
        });
    }

    fn navigation_trust(&self, session_id: &str) -> BrowserNavigationTrustV1 {
        self.with_operator(|state| {
            state
                .navigation_trust
                .get(session_id)
                .cloned()
                .unwrap_or_default()
        })
    }

    fn set_navigation_trust(&self, session_id: &str, trust: BrowserNavigationTrustV1) {
        self.with_operator_mut(|state| {
            state.navigation_trust.insert(session_id.to_string(), trust);
        });
    }

    fn push_action(&self, session_id: &str, entry: BrowserActionEntry) {
        self.with_operator_mut(|state| {
            let actions = state.actions.entry(session_id.to_string()).or_default();
            actions.push(entry);
            if actions.len() > 500 {
                actions.drain(..actions.len() - 500);
            }
        });
    }

    async fn open_browser_session(&self, session_id: &str, url: &str) -> Result<String, String> {
        let store = self
            .browser_store(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let host_policy = self
            .host_policy_snapshot(session_id)
            .into_iter()
            .map(|(host, decision)| {
                (
                    host,
                    match decision {
                        HostPolicyDecision::Allow => BrowserNetworkDecisionV1::Allow,
                        HostPolicyDecision::Ask => BrowserNetworkDecisionV1::Ask,
                        HostPolicyDecision::Block => BrowserNetworkDecisionV1::Block,
                    },
                )
            })
            .collect();
        let browser = Arc::new(
            BrowserSession::open_owned_with_navigation_trust_and_host_policy(
                url,
                session_id,
                self.navigation_trust(session_id),
                host_policy,
            )
            .await?,
        );
        let id = browser.id.clone();
        let mut browsers = store.lock().await;
        // Read under the store's lock: a pause made while Chrome started is not lost.
        browser.set_operator_paused(self.is_paused(session_id));
        browsers.insert(id.clone(), browser);
        Ok(id)
    }

    async fn close_browser_session(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> Result<(), String> {
        let store = self
            .browser_store(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let browser = store
            .lock()
            .await
            .remove(browser_session_id)
            .and_then(|entry| browser_session_of(&entry))
            .ok_or_else(|| format!("{BROWSER_SESSION_NOT_FOUND}{browser_session_id}"))?;
        browser.shutdown().await;
        Ok(())
    }

    async fn navigate_browser_session_with_observation(
        &self,
        session_id: &str,
        browser_session_id: &str,
        url: &str,
    ) -> Result<BrowserObservationV1, String> {
        let store = self
            .browser_store(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let browser = store
            .lock()
            .await
            .get(browser_session_id)
            .and_then(browser_session_of)
            .ok_or_else(|| format!("{BROWSER_SESSION_NOT_FOUND}{browser_session_id}"))?;
        browser.navigate_with_observation(url).await
    }

    async fn reload_browser_session_with_observation(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> Result<BrowserObservationV1, String> {
        self.browser_session(session_id, browser_session_id)
            .await?
            .reload_with_observation()
            .await
    }

    async fn navigate_browser_history_with_observation(
        &self,
        session_id: &str,
        browser_session_id: &str,
        forward: bool,
    ) -> Result<BrowserObservationV1, String> {
        let browser = self.browser_session(session_id, browser_session_id).await?;
        if forward {
            browser.forward_with_observation().await
        } else {
            browser.back_with_observation().await
        }
    }

    async fn apply_viewport(
        &self,
        session_id: &str,
        viewport: &ViewportInfo,
    ) -> Result<(), String> {
        let store = self
            .browser_store(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let browsers: Vec<_> = store
            .lock()
            .await
            .values()
            .filter_map(browser_session_of)
            .collect();
        for browser in browsers {
            browser
                .set_viewport(
                    viewport.width,
                    viewport.height,
                    viewport.device_scale_factor,
                )
                .await?;
        }
        Ok(())
    }

    async fn apply_zoom(&self, session_id: &str, zoom: f64) -> Result<(), String> {
        let store = self
            .browser_store(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        let browsers: Vec<_> = store
            .lock()
            .await
            .values()
            .filter_map(browser_session_of)
            .collect();
        for browser in browsers {
            browser.set_zoom(zoom).await?;
        }
        Ok(())
    }

    async fn browser_session_url(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> Result<String, String> {
        Ok(self
            .browser_session(session_id, browser_session_id)
            .await?
            .url()
            .await)
    }

    async fn screenshot_browser_session(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> Result<Vec<u8>, String> {
        self.browser_session(session_id, browser_session_id)
            .await?
            .screenshot()
            .await
    }

    async fn console_lines(
        &self,
        session_id: &str,
        browser_session_id: &str,
    ) -> Result<Vec<ConsoleLineView>, String> {
        let browser = self.browser_session(session_id, browser_session_id).await?;
        Ok(browser
            .console_lines()
            .await
            .into_iter()
            .map(|line| ConsoleLineView {
                level: line.level,
                text: line.text,
            })
            .collect())
    }

    async fn dispatch_annotation(
        &self,
        session_id: &str,
        annotation: StoredAnnotation,
    ) -> Result<u64, String> {
        let session = self
            .daemon
            .get_session(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        session
            .send_route_bound_text(super::annotations::render_annotation_message(&annotation))
            .await?;
        Ok(super::types::now_millis())
    }
}

pub fn daemon_browser_workspace_routes<S>(daemon: CollaborationCtx) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    // A deleted session's pause, policy, action log and annotations go with it.
    rightkit_agent_server_session::session_end::on_session_deleted(|session_id| {
        Box::pin(async move { forget_browser_session(&session_id).await })
    });
    super::routes::browser_workspace_routes(
        Arc::new(DaemonBrowserWorkspaceServices::shared(daemon)),
        shared_browser_workspace().state.clone(),
    )
    .with_state::<S>(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn ended_sessions_leave_no_workspace_state() {
        let ids: Vec<String> = (0..1000).map(|i| format!("forget-test-{i}")).collect();
        let shared = shared_browser_workspace();
        {
            let mut operator = shared
                .operator
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for id in &ids {
                operator.paused.insert(id.clone());
                operator.actions.insert(id.clone(), Vec::new());
                operator.host_policy.insert(id.clone(), HashMap::new());
                operator
                    .navigation_trust
                    .insert(id.clone(), BrowserNavigationTrustV1::default());
                operator.viewports.insert(
                    id.clone(),
                    ViewportInfo {
                        width: 800,
                        height: 600,
                        device_scale_factor: 1.0,
                    },
                );
                operator.zoom.insert(id.clone(), 1.0);
            }
        }
        shared
            .state
            .annotations()
            .lock()
            .await
            .extend(ids.iter().map(|id| (id.clone(), Vec::new())));

        for id in &ids {
            forget_browser_session(id).await;
        }

        {
            let operator = shared
                .operator
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert!(ids.iter().all(|id| {
                !operator.paused.contains(id)
                    && !operator.actions.contains_key(id)
                    && !operator.host_policy.contains_key(id)
                    && !operator.navigation_trust.contains_key(id)
                    && !operator.viewports.contains_key(id)
                    && !operator.zoom.contains_key(id)
            }));
        }
        let annotations = shared.state.annotations();
        let map = annotations.lock().await;
        assert!(ids.iter().all(|id| !map.contains_key(id)));
    }
}
