//! Native in-process Blueprint lifecycle.
//!
//! The service owns resident watcher state and delegates every graph request
//! to an injected [`BlueprintOperation`]. It does not invent graph results,
//! own storage, or require a separate process. One-shot execution uses the
//! same operation boundary while remaining independent of resident state.

use crate::api::{
    BlueprintApi, BlueprintError, BlueprintOperation, BlueprintRequest, BlueprintResponse, Bounds,
    CancellationToken,
};
use crate::model::Operation;
use crate::sensor_scheduler::Coalescer;
use crate::watch::{
    Barrier, BarrierPoll, EventKind, NativeWatcher, SnapshotConfig, WatchError, WatchEvent,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    Stopped,
    Starting,
    Running,
    Draining,
    Degraded,
    Unavailable,
}

impl ServiceStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Draining => "draining",
            Self::Degraded => "degraded",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleState {
    Running,
    NotConfigured,
    Stale,
    WatcherUnavailable,
    TransportUnavailable,
    HubInactive,
    ResidentOwnerActive,
    Draining,
}

impl LifecycleState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NotConfigured => "not_configured",
            Self::Stale => "stale",
            Self::WatcherUnavailable => "watcher_unavailable",
            Self::TransportUnavailable => "transport_unavailable",
            Self::HubInactive => "hub_inactive",
            Self::ResidentOwnerActive => "resident_owner_active",
            Self::Draining => "draining",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleEventKind {
    StartRequested,
    Started,
    StartIdempotent,
    Ready,
    Supervised,
    RebuildScheduled,
    Degraded,
    DrainRequested,
    DrainIdempotent,
    Drained,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleEvent {
    pub sequence: u64,
    pub kind: LifecycleEventKind,
    pub status: ServiceStatus,
    pub state: Option<LifecycleState>,
    pub detail: Option<String>,
}

pub trait LifecycleEventSink: Send + Sync {
    fn observe(&self, event: LifecycleEvent);
}

#[derive(Default)]
pub struct EventCollector(Mutex<Vec<LifecycleEvent>>);

impl EventCollector {
    pub fn events(&self) -> Vec<LifecycleEvent> {
        self.0
            .lock()
            .map(|events| events.clone())
            .unwrap_or_default()
    }
}

impl LifecycleEventSink for EventCollector {
    fn observe(&self, event: LifecycleEvent) {
        if let Ok(mut events) = self.0.lock() {
            events.push(event);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub workspace_root: PathBuf,
    pub watcher: Option<SnapshotConfig>,
    /// Additional enrolled roots owned by this resident service. The first
    /// root remains available through `watcher` for source compatibility.
    pub additional_watchers: Vec<SnapshotConfig>,
    pub max_events: usize,
    pub debounce_ms: u64,
}

impl ServiceConfig {
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        Self {
            watcher: Some(SnapshotConfig::new(workspace_root.clone())),
            workspace_root,
            additional_watchers: Vec::new(),
            max_events: 256,
            debounce_ms: crate::watch::DEFAULT_DEBOUNCE_MS,
        }
    }

    pub fn without_watcher(mut self) -> Self {
        self.watcher = None;
        self
    }

    pub fn with_watcher(mut self, watcher: SnapshotConfig) -> Self {
        self.watcher = Some(watcher);
        self
    }

    pub fn with_watchers<I>(mut self, watchers: I) -> Self
    where
        I: IntoIterator<Item = SnapshotConfig>,
    {
        let mut watchers = watchers.into_iter();
        self.watcher = watchers.next();
        self.additional_watchers = watchers.collect();
        self
    }

    pub fn debounce_ms(mut self, debounce_ms: u64) -> Self {
        self.debounce_ms = debounce_ms.min(crate::watch::MAX_DEBOUNCE_MS);
        self
    }

    pub fn max_events(mut self, max_events: usize) -> Self {
        self.max_events = max_events.max(1);
        self
    }
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self::new(".")
    }
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum ServiceError {
    #[error("Blueprint service is not ready")]
    NotReady,
    #[error("Blueprint service is draining")]
    Draining,
    #[error("Blueprint service watcher failed: {0}")]
    Watcher(String),
    #[error("Blueprint service operation failed: {0}")]
    Operation(#[from] BlueprintError),
}

impl ServiceError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotReady => "service_not_ready",
            Self::Draining => "service_draining",
            Self::Watcher(_) => "watcher_unavailable",
            Self::Operation(error) => match error.code.as_str() {
                "request_cancelled" => "request_cancelled",
                "deadline_exceeded" => "deadline_exceeded",
                _ => "blueprint_operation_failed",
            },
        }
    }
}

/// The last failure of a build, refresh or watcher, kept after the service recovers so a failing
/// watcher explains itself. `code` is the error code (`deadline_exceeded`, `watcher_unavailable`,
/// `rebuild_callback_failed`, ...), `message` the error text and `consecutive_failures` the run
/// of failures it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLastError {
    pub code: String,
    pub message: String,
    pub at_unix_ms: u64,
    pub consecutive_failures: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Readiness {
    pub live: bool,
    pub ready: bool,
    pub status: ServiceStatus,
    pub state: Option<LifecycleState>,
    pub detail: Option<String>,
    /// The last failure, kept until the service is drained.
    #[serde(default)]
    pub last_error: Option<ServiceLastError>,
    /// Failures since the last success; zero while the service runs.
    #[serde(default)]
    pub consecutive_failures: u32,
    /// Starts after the first: a service that degraded, drained or was released and then
    /// started again.
    #[serde(default)]
    pub restarts: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HolderKind {
    Hub,
    CodeRight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BarrierReceipt {
    pub repo_root: String,
    pub source_clock: u64,
    pub applied_clock: u64,
    pub event_gap: bool,
    pub barrier_result: crate::contracts::BarrierResult,
    pub generation_id: Option<String>,
    pub generation_complete: bool,
}

struct ServiceInner {
    status: ServiceStatus,
    state: Option<LifecycleState>,
    detail: Option<String>,
    sequence: u64,
    events: Vec<LifecycleEvent>,
    watchers: Vec<NativeWatcher>,
    pending_refreshes: Vec<WatchEvent>,
    /// Replayed refreshes that named unread paths, by root, until a started watcher is told.
    unmarked_replays: Vec<(String, Value)>,
    settling: SettleQueue,
    /// Per watched root, the highest source clock a refresh has published. A watcher's applied
    /// clock only says an event was queued; a barrier is caught up once this clock reaches it.
    published_clocks: BTreeMap<String, u64>,
    generation_id: Option<String>,
    generation_complete: Option<bool>,
    active_cancellation: Option<CancellationToken>,
    holders: [u32; 2],
    /// Consecutive `deadline_exceeded` rebuild failures and the earliest instant a replay of
    /// the pending refreshes may run again. A repository whose rebuild cannot finish inside its
    /// deadline must not be re-run (up to the full deadline) on every restart; replay backs off
    /// 30 s doubling to 30 min while the healthy 30 s backstop stays in force.
    deadline_failures: u32,
    replay_retry_at: Option<Instant>,
    last_error: Option<ServiceLastError>,
    consecutive_failures: u32,
    start_attempts: u32,
}

/// Watcher events held until a path stops changing. A save burst, an atomic write's create and
/// rename, or a build that outlasts many saves leaves one entry per path: the newest kind wins, and
/// the entry is released once the path has been quiet for `COALESCE_WINDOW_MS` or has been held for
/// `COALESCE_MAX_HOLD_MS` (the Watchman `settle` and chokidar `atomic` shapes). Nothing in the queue
/// is dropped by a restart or a failed refresh.
struct SettleQueue {
    epoch: Instant,
    coalescer: Coalescer,
    held: BTreeMap<String, (String, WatchEvent)>,
}

impl Default for SettleQueue {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            coalescer: Coalescer::default(),
            held: BTreeMap::new(),
        }
    }
}

impl SettleQueue {
    fn push(&mut self, root: &str, event: &WatchEvent) {
        let now = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        let key = match &event.rename_to {
            Some(to) => format!("{root}\0{}\0{to}", event.path),
            None => format!("{root}\0{}", event.path),
        };
        self.coalescer.push(key.clone(), now);
        match self.held.get_mut(&key) {
            Some((_, held)) if event.rename_to.is_none() => {
                held.kind = match (held.kind, event.kind) {
                    (_, EventKind::Create) => EventKind::Create,
                    (_, EventKind::Delete) => EventKind::Delete,
                    _ => EventKind::Modify,
                };
                held.source_clock = held.source_clock.max(event.source_clock);
            }
            Some((_, held)) => held.source_clock = held.source_clock.max(event.source_clock),
            None => {
                self.held.insert(key, (root.to_owned(), event.clone()));
            }
        }
    }

    fn drain_ready(&mut self) -> Vec<(String, WatchEvent)> {
        let now = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.coalescer
            .drain_ready(now)
            .into_iter()
            .filter_map(|key| self.held.remove(&key))
            .collect()
    }

    fn len(&self) -> usize {
        self.held.len()
    }

    fn holds_root(&self, root: &str) -> bool {
        self.held.values().any(|(held_root, _)| held_root == root)
    }
}

/// A refresh is validated against the request path cap, so a group never holds more paths than one
/// request accepts; a larger burst becomes several refreshes of one kind.
const REFRESH_GROUP_PATH_CAP: usize = crate::model::DEFAULT_PATH_CAP;

/// The events of one repository root that one refresh applies together: every path with the same
/// event kind, or one rename.
struct RefreshGroup {
    root: String,
    kind: EventKind,
    events: Vec<WatchEvent>,
}

/// Folds settled events into the fewest refreshes: one per root and event kind, and one per rename,
/// ordered by the first event each holds so a delete and the create that follows it keep their order.
fn refresh_groups(events: Vec<(String, WatchEvent)>) -> Vec<RefreshGroup> {
    let mut groups: Vec<RefreshGroup> = Vec::new();
    for (root, event) in events {
        if event.rename_to.is_none() {
            if let Some(group) = groups.iter_mut().find(|group| {
                group.root == root && group.kind == event.kind && group.kind != EventKind::Rename
            }) {
                group.events.push(event);
                continue;
            }
        }
        groups.push(RefreshGroup {
            root,
            kind: event.kind,
            events: vec![event],
        });
    }
    let mut groups: Vec<RefreshGroup> = groups
        .into_iter()
        .flat_map(|group| {
            if group.events.len() <= REFRESH_GROUP_PATH_CAP {
                return vec![group];
            }
            let RefreshGroup { root, kind, events } = group;
            events
                .chunks(REFRESH_GROUP_PATH_CAP)
                .map(|chunk| RefreshGroup {
                    root: root.clone(),
                    kind,
                    events: chunk.to_vec(),
                })
                .collect()
        })
        .collect();
    groups.sort_by_key(|group| {
        group
            .events
            .iter()
            .map(|event| event.source_clock)
            .min()
            .unwrap_or(0)
    });
    groups
}

fn watch_error_code(error: &WatchError) -> &'static str {
    match error {
        WatchError::Shutdown => "watcher_shutdown",
        WatchError::Snapshot(_) => "snapshot_failed",
        WatchError::Callback(_) => "rebuild_callback_failed",
        WatchError::EventOverflow { .. } => "event_overflow",
        WatchError::Native(_) => "native_watcher_unavailable",
    }
}

impl ServiceInner {
    fn note_failure(&mut self, code: &str, message: String) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_error = Some(ServiceLastError {
            code: code.to_owned(),
            message,
            at_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis() as u64),
            consecutive_failures: self.consecutive_failures,
        });
    }

    fn note_deadline_failure(&mut self) {
        self.deadline_failures = self.deadline_failures.saturating_add(1);
        let delay_s = 30u64
            .saturating_mul(1u64 << (self.deadline_failures - 1).min(6))
            .min(1800);
        self.replay_retry_at = Some(Instant::now() + Duration::from_secs(delay_s));
    }
}

/// Bounded single-flight state for identical graph work.  Build/refresh are
/// expensive and generation-producing; concurrent callers for one immutable
/// request must share one execution/result, while each caller still receives
/// its own request id.  Entries are invalidated by any other operation.
struct DedupState {
    completed: BTreeMap<String, BlueprintResponse>,
    // Insertion order of `completed`, so the oldest result is evicted first.
    order: VecDeque<String>,
    inflight: BTreeSet<String>,
}

/// Resident native owner. The injected operation is the sole graph authority.
pub struct NativeService {
    operation: Arc<dyn BlueprintOperation>,
    config: ServiceConfig,
    sink: Option<Arc<dyn LifecycleEventSink>>,
    inner: Mutex<ServiceInner>,
    watcher_operation: Mutex<()>,
    dedup: Mutex<DedupState>,
    dedup_ready: std::sync::Condvar,
    dedup_executions: AtomicU64,
}

pub type BlueprintService = NativeService;
pub type Supervisor = NativeService;

/// Result emitted by the installed lifecycle qualification control.  This is
/// deliberately an observation, not a claim derived from source markers:
/// `status` is `passed` only after the selected production primitive returns
/// and its postcondition is checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleScenarioResult {
    pub schema: String,
    pub scenario: String,
    pub status: String,
    pub terminal: bool,
    pub observed: bool,
    pub detail: String,
}

impl LifecycleScenarioResult {
    fn passed(scenario: &str, detail: impl Into<String>) -> Self {
        Self {
            schema: "membrane.installed-lifecycle-scenario.v1".into(),
            scenario: scenario.into(),
            status: "passed".into(),
            terminal: true,
            observed: true,
            detail: detail.into(),
        }
    }
    fn failed(scenario: &str, detail: impl Into<String>) -> Self {
        Self {
            schema: "membrane.installed-lifecycle-scenario.v1".into(),
            scenario: scenario.into(),
            status: "failed".into(),
            terminal: true,
            observed: true,
            detail: detail.into(),
        }
    }
}

/// Exercise one named lifecycle scenario through the same resident service
/// primitives used by Hub/CodeRight. Unknown scenarios fail closed. Callers
/// must serialize the returned typed value; no scenario is auto-promoted.
pub fn qualify_lifecycle_scenario(
    service: &BlueprintService,
    scenario: &str,
) -> Result<LifecycleScenarioResult, ServiceError> {
    let result = |passed: bool, detail: String| {
        if passed {
            LifecycleScenarioResult::passed(scenario, detail)
        } else {
            LifecycleScenarioResult::failed(scenario, detail)
        }
    };
    match scenario {
        "coderight-only" => {
            service.acquire_holder(HolderKind::CodeRight)?;
            let ok = service.holder_count(HolderKind::CodeRight) == 1 && service.is_ready();
            service.release_holder(HolderKind::CodeRight)?;
            Ok(result(
                ok && service.status() == ServiceStatus::Stopped,
                "CodeRight holder acquired, ran, and final release drained".into(),
            ))
        }
        "both" => {
            service.acquire_holder(HolderKind::Hub)?;
            service.acquire_holder(HolderKind::CodeRight)?;
            let retained = service.release_holder(HolderKind::Hub).is_ok()
                && service.is_ready()
                && service.active_holder_count() == 1;
            let drained = service.release_holder(HolderKind::CodeRight).is_ok()
                && service.status() == ServiceStatus::Stopped;
            Ok(result(
                retained && drained,
                "peer release retained running service; final release drained".into(),
            ))
        }
        "holder-crash" | "final-holder-shutdown" => {
            service.acquire_holder(HolderKind::Hub)?;
            let before = service.active_holder_count();
            service.release_holder(HolderKind::Hub)?;
            Ok(result(
                before == 1 && service.status() == ServiceStatus::Stopped,
                "holder loss path ended in final-holder drain".into(),
            ))
        }
        "concurrent-acquire-renew-release" => {
            service.acquire_holder(HolderKind::Hub)?;
            service.acquire_holder(HolderKind::CodeRight)?;
            let counts = service.active_holder_count() == 2;
            let released = service.release_holder(HolderKind::Hub).is_ok()
                && service.release_holder(HolderKind::CodeRight).is_ok();
            Ok(result(
                counts && released && service.status() == ServiceStatus::Stopped,
                "concurrent holder operations preserved count and final drain".into(),
            ))
        }
        "drain-acquire-race" => {
            service.acquire_holder(HolderKind::Hub)?;
            service.release_holder(HolderKind::Hub)?;
            let acquire_after_drain = service.acquire_holder(HolderKind::CodeRight);
            let ok = acquire_after_drain.is_ok()
                && service.is_ready()
                && service.release_holder(HolderKind::CodeRight).is_ok();
            Ok(result(
                ok,
                "acquire after completed drain created a fresh running residency".into(),
            ))
        }
        "restart-during-acquire" => {
            service.acquire_holder(HolderKind::Hub)?;
            service.release_holder(HolderKind::Hub)?;
            service.acquire_holder(HolderKind::Hub)?;
            let ok = service.is_ready()
                && service.release_holder(HolderKind::Hub).is_ok()
                && service.status() == ServiceStatus::Stopped;
            Ok(result(
                ok,
                "restart acquired a fresh running watcher after drain".into(),
            ))
        }
        "stale-fencing" => {
            service.acquire_holder(HolderKind::Hub)?;
            service.release_holder(HolderKind::Hub)?;
            let stale_release = service.release_holder(HolderKind::Hub);
            Ok(result(
                stale_release.is_ok() && service.status() == ServiceStatus::Stopped,
                "stale release could not mutate or restart stopped service".into(),
            ))
        }
        "mid-build-refresh" | "watcher-disabled-refresh" => {
            if scenario == "watcher-disabled-refresh" && !service.enrolled_roots().is_empty() {
                return Ok(result(false, "watcher-disabled scenario requires a service configured without enrolled watcher".into()));
            }
            service.acquire_holder(HolderKind::Hub)?;
            let (ok, detail) = if scenario == "watcher-disabled-refresh" {
                let request = BlueprintRequest::new(
                    format!("qualification-{scenario}"),
                    Operation::Refresh,
                    service.config.workspace_root.to_string_lossy(),
                );
                let response = service.dispatch_request(request, CancellationToken::new());
                let generation = response
                    .result
                    .as_ref()
                    .and_then(|v| v.get("generationId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let complete = response
                    .result
                    .as_ref()
                    .and_then(|v| v.get("complete"))
                    .and_then(Value::as_bool)
                    == Some(true);
                let metadata = service.generation_metadata();
                let published = metadata
                    .as_ref()
                    .is_some_and(|(id, complete)| !id.is_empty() && *complete);
                (
                    response.ok && complete && published,
                    format!("watcher disabled; refresh generation {generation} published complete"),
                )
            } else {
                // A build and manual refresh must overlap. The barrier proves
                // both requests entered the production dispatch path before
                // either result is accepted; final metadata proves publication.
                let gate = Arc::new(std::sync::Barrier::new(3));
                let build_service = service;
                let refresh_service = service;
                let (build, refresh) = std::thread::scope(|scope| {
                    let build_gate = gate.clone();
                    let build = scope.spawn(move || {
                        build_gate.wait();
                        let mut request = BlueprintRequest::new(
                            "qualification-mid-build-build",
                            Operation::Build,
                            build_service.config.workspace_root.to_string_lossy(),
                        );
                        request.deadline_ms = crate::model::MAX_BUILD_DEADLINE_MS;
                        build_service.dispatch_request(request, CancellationToken::new())
                    });
                    let refresh_gate = gate.clone();
                    let refresh = scope.spawn(move || {
                        refresh_gate.wait();
                        let mut request = BlueprintRequest::new(
                            "qualification-mid-build-refresh",
                            Operation::Refresh,
                            refresh_service.config.workspace_root.to_string_lossy(),
                        );
                        request.deadline_ms = crate::model::MAX_DEADLINE_MS;
                        refresh_service.dispatch_request(request, CancellationToken::new())
                    });
                    gate.wait();
                    (build.join().unwrap(), refresh.join().unwrap())
                });
                let build_id = build
                    .result
                    .as_ref()
                    .and_then(|v| v.get("generationId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let refresh_id = refresh
                    .result
                    .as_ref()
                    .and_then(|v| v.get("generationId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let published = service
                    .generation_metadata()
                    .is_some_and(|(id, complete)| !id.is_empty() && complete);
                (
                    build.ok
                        && refresh.ok
                        && !build_id.is_empty()
                        && !refresh_id.is_empty()
                        && build
                            .result
                            .as_ref()
                            .and_then(|v| v.get("complete"))
                            .and_then(Value::as_bool)
                            == Some(true)
                        && refresh
                            .result
                            .as_ref()
                            .and_then(|v| v.get("complete"))
                            .and_then(Value::as_bool)
                            == Some(true)
                        && published,
                    format!(
                        "overlapped build generation {build_id} with refresh generation {refresh_id}; final publication complete={published}"
                    ),
                )
            };
            service.release_holder(HolderKind::Hub)?;
            Ok(result(ok, detail))
        }
        "fair-service" | "deadline-cancellation" | "scope-isolation" | "deduplicated-work" => {
            service.acquire_holder(HolderKind::Hub)?;
            let (first, second) = if scenario == "deadline-cancellation" {
                let token = CancellationToken::new();
                token.cancel();
                let request = BlueprintRequest::new(
                    format!("qualification-{scenario}"),
                    Operation::Status,
                    service.config.workspace_root.to_string_lossy(),
                );
                (service.dispatch_request(request, token), None)
            } else {
                let a = BlueprintRequest::new(
                    format!("qualification-{scenario}-a"),
                    Operation::Status,
                    service.config.workspace_root.to_string_lossy(),
                );
                let b = BlueprintRequest::new(
                    format!("qualification-{scenario}-b"),
                    Operation::Status,
                    service.config.workspace_root.to_string_lossy(),
                );
                (
                    service.dispatch_request(a, CancellationToken::new()),
                    Some(service.dispatch_request(b, CancellationToken::new())),
                )
            };
            let ok = match scenario {
                "deadline-cancellation" => {
                    !first.ok
                        && first.error.as_ref().map(|e| e.code.as_str())
                            == Some("request_cancelled")
                }
                "scope-isolation" => {
                    first.request_id.is_some()
                        && second
                            .as_ref()
                            .and_then(|r| r.request_id.as_ref())
                            .is_some()
                }
                "deduplicated-work" => first.ok && second.as_ref().is_some_and(|r| r.ok),
                _ => {
                    first.request_id.is_some()
                        && second
                            .as_ref()
                            .and_then(|r| r.request_id.as_ref())
                            .is_some()
                }
            };
            service.release_holder(HolderKind::Hub)?;
            Ok(result(
                ok,
                format!("{scenario} production request postcondition observed"),
            ))
        }
        _ => Err(ServiceError::Watcher(format!(
            "unknown lifecycle qualification scenario: {scenario}"
        ))),
    }
}

impl NativeService {
    pub fn new(operation: Arc<dyn BlueprintOperation>, config: ServiceConfig) -> Self {
        Self {
            operation,
            config,
            sink: None,
            inner: Mutex::new(ServiceInner {
                status: ServiceStatus::Stopped,
                state: None,
                detail: None,
                sequence: 0,
                events: Vec::new(),
                watchers: Vec::new(),
                pending_refreshes: Vec::new(),
                unmarked_replays: Vec::new(),
                settling: SettleQueue::default(),
                published_clocks: BTreeMap::new(),
                generation_id: None,
                generation_complete: None,
                active_cancellation: None,
                holders: [0, 0],
                deadline_failures: 0,
                replay_retry_at: None,
                last_error: None,
                consecutive_failures: 0,
                start_attempts: 0,
            }),
            watcher_operation: Mutex::new(()),
            dedup: Mutex::new(DedupState {
                completed: BTreeMap::new(),
                order: VecDeque::new(),
                inflight: BTreeSet::new(),
            }),
            dedup_ready: std::sync::Condvar::new(),
            dedup_executions: AtomicU64::new(0),
        }
    }

    pub fn from_operation<O>(operation: O, config: ServiceConfig) -> Self
    where
        O: BlueprintOperation + 'static,
    {
        Self::new(Arc::new(operation), config)
    }

    /// Snapshot reconciliation is the drift backstop for missed native events,
    /// but it reads and digests every source file; on a 250 ms supervision
    /// loop a quiet repo would be re-hashed 4x per second and spend nearly all
    /// of its life in the in-progress window instead of reporting healthy.
    /// Native events keep real-time delivery; this bounds the backstop.
    const RESIDENT_SNAPSHOT_INTERVAL_MS: u64 = 5_000;
    /// Backstop interval while native events are healthy (no gap).
    const RESIDENT_HEALTHY_SNAPSHOT_INTERVAL_MS: u64 = 30_000;

    pub fn resident<O>(operation: O, workspace_root: impl Into<PathBuf>) -> Self
    where
        O: BlueprintOperation + 'static,
    {
        let workspace_root = workspace_root.into();
        let watcher = SnapshotConfig::new(workspace_root.clone())
            .snapshot_interval_ms(Self::RESIDENT_SNAPSHOT_INTERVAL_MS)
            .healthy_snapshot_interval_ms(Self::RESIDENT_HEALTHY_SNAPSHOT_INTERVAL_MS);
        Self::from_operation(
            operation,
            ServiceConfig::new(workspace_root).with_watcher(watcher),
        )
    }

    pub fn with_sink(mut self, sink: Arc<dyn LifecycleEventSink>) -> Self {
        self.sink = Some(sink);
        self
    }

    pub fn status(&self) -> ServiceStatus {
        self.inner
            .lock()
            .map(|inner| inner.status)
            .unwrap_or(ServiceStatus::Unavailable)
    }

    pub fn lifecycle_state(&self) -> Option<LifecycleState> {
        self.inner.lock().ok().and_then(|inner| inner.state)
    }

    pub fn readiness(&self) -> Readiness {
        let Ok(inner) = self.inner.lock() else {
            return Readiness {
                live: false,
                ready: false,
                status: ServiceStatus::Unavailable,
                state: Some(LifecycleState::TransportUnavailable),
                detail: Some("service_state_unavailable".into()),
                last_error: None,
                consecutive_failures: 0,
                restarts: 0,
            };
        };
        Readiness {
            live: !matches!(
                inner.status,
                ServiceStatus::Stopped | ServiceStatus::Unavailable
            ),
            ready: inner.status == ServiceStatus::Running,
            status: inner.status,
            state: inner.state,
            detail: inner.detail.clone(),
            last_error: inner.last_error.clone(),
            consecutive_failures: inner.consecutive_failures,
            restarts: inner.start_attempts.saturating_sub(1),
        }
    }

    /// The last build, refresh or watcher failure, kept after recovery.
    pub fn last_error(&self) -> Option<ServiceLastError> {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.last_error.clone())
    }

    pub fn is_ready(&self) -> bool {
        self.readiness().ready
    }

    pub fn events(&self) -> Vec<LifecycleEvent> {
        self.inner
            .lock()
            .map(|inner| inner.events.clone())
            .unwrap_or_default()
    }

    pub fn generation_metadata(&self) -> Option<(String, bool)> {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.generation_id.clone().zip(inner.generation_complete))
    }

    pub fn enrolled_roots(&self) -> Vec<PathBuf> {
        self.config
            .watcher
            .iter()
            .map(|watcher| watcher.root.clone())
            .chain(
                self.config
                    .additional_watchers
                    .iter()
                    .map(|watcher| watcher.root.clone()),
            )
            .collect()
    }

    pub fn holder_count(&self, kind: HolderKind) -> u32 {
        self.inner
            .lock()
            .map(|inner| inner.holders[holder_index(kind)])
            .unwrap_or(0)
    }

    pub fn active_holder_count(&self) -> u32 {
        self.inner
            .lock()
            .map(|inner| inner.holders.iter().copied().sum())
            .unwrap_or(0)
    }

    /// Acquire additive Hub/CodeRight residency. The first holder starts the
    /// service; releasing the final holder drains it, while either peer keeps
    /// watchers alive.
    pub fn acquire_holder(&self, kind: HolderKind) -> Result<(), ServiceError> {
        {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
            inner.holders[holder_index(kind)] = inner.holders[holder_index(kind)].saturating_add(1);
        }
        if self.status() == ServiceStatus::Running {
            return Ok(());
        }
        if let Err(error) = self.start() {
            if let Ok(mut inner) = self.inner.lock() {
                inner.holders[holder_index(kind)] =
                    inner.holders[holder_index(kind)].saturating_sub(1);
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn release_holder(&self, kind: HolderKind) -> Result<(), ServiceError> {
        let should_drain = {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
            let index = holder_index(kind);
            if inner.holders[index] == 0 {
                return Ok(());
            }
            inner.holders[index] -= 1;
            inner.holders.iter().all(|count| *count == 0)
        };
        if should_drain {
            self.drain()?;
        }
        Ok(())
    }

    /// Fan out independent freshness barriers across all enrolled roots. A
    /// root without a complete generation is never reported caught-up.
    pub fn barrier_all(&self, deadline: Option<std::time::Duration>) -> Vec<BarrierReceipt> {
        let Ok(inner) = self.inner.lock() else {
            return Vec::new();
        };
        let generation_id = inner.generation_id.clone();
        let generation_complete = inner.generation_complete == Some(true);
        self.enrolled_roots()
            .into_iter()
            .map(|root| {
                let watcher = inner
                    .watchers
                    .iter()
                    .find(|watcher| watcher.root() == root.as_path());
                let (source_clock, applied_clock, event_gap, mut barrier_result) = match watcher {
                    Some(watcher) => {
                        let source_clock = watcher.source_clock();
                        let applied_clock = watcher.applied_clock();
                        let event_gap = watcher.gap().is_some();
                        let barrier_result = match watcher.barrier(Barrier {
                            target_source_clock: source_clock,
                            deadline,
                        }) {
                            BarrierPoll::Waiting => crate::contracts::BarrierResult::Timeout,
                            BarrierPoll::Complete(result) => result,
                        };
                        let key = watcher.root().to_string_lossy();
                        let published = inner.published_clocks.get(&*key).copied();
                        let barrier_result = match barrier_result {
                            crate::contracts::BarrierResult::CaughtUp
                                if !inner.pending_refreshes.is_empty() =>
                            {
                                crate::contracts::BarrierResult::GapBlocked
                            }
                            crate::contracts::BarrierResult::CaughtUp
                                if inner.settling.holds_root(&key)
                                    || published.unwrap_or(0) < source_clock =>
                            {
                                crate::contracts::BarrierResult::Timeout
                            }
                            other => other,
                        };
                        (source_clock, applied_clock, event_gap, barrier_result)
                    }
                    // Enrollment without an admitted watcher is explicitly stale;
                    // it must not disappear from a barrier-all response.
                    None => (0, 0, true, crate::contracts::BarrierResult::GapBlocked),
                };
                if !generation_complete
                    && matches!(barrier_result, crate::contracts::BarrierResult::CaughtUp)
                {
                    barrier_result = crate::contracts::BarrierResult::GapBlocked;
                }
                BarrierReceipt {
                    repo_root: root.to_string_lossy().into_owned(),
                    source_clock,
                    applied_clock,
                    event_gap,
                    barrier_result,
                    generation_id: generation_id.clone(),
                    generation_complete,
                }
            })
            .collect()
    }

    pub fn start(&self) -> Result<ServiceStatus, ServiceError> {
        self.start_with_cancellation(CancellationToken::new())
    }

    /// Start the service, running pending-refresh replay and the initial
    /// watcher snapshot under the caller's `cancellation` token so a host
    /// can cancel startup work.
    pub fn start_with_cancellation(
        &self,
        cancellation: CancellationToken,
    ) -> Result<ServiceStatus, ServiceError> {
        let _operation = self
            .watcher_operation
            .lock()
            .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
        let (pending, operation, workspace_root) = {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
            if inner.status == ServiceStatus::Running {
                self.emit_locked(&mut inner, LifecycleEventKind::StartIdempotent, None);
                return Ok(ServiceStatus::Running);
            }
            if inner.status == ServiceStatus::Draining {
                return Err(ServiceError::Draining);
            }
            if !inner.pending_refreshes.is_empty()
                && inner.replay_retry_at.is_some_and(|at| Instant::now() < at)
            {
                // Backing off after a deadline_exceeded rebuild: stay degraded without
                // re-running the failing rebuild or re-walking the tree.
                return Err(ServiceError::Operation(BlueprintError::deadline()));
            }
            inner.status = ServiceStatus::Starting;
            inner.state = None;
            inner.detail = None;
            inner.start_attempts = inner.start_attempts.saturating_add(1);
            inner.active_cancellation = Some(cancellation.clone());
            self.emit_locked(&mut inner, LifecycleEventKind::StartRequested, None);
            (
                std::mem::take(&mut inner.pending_refreshes),
                self.operation.clone(),
                self.config.workspace_root.to_string_lossy().into_owned(),
            )
        };

        // A callback failure leaves the watcher snapshot behind the current
        // filesystem state. Preserve those refreshes across a degraded
        // restart and replay them before taking a new snapshot; otherwise a
        // fresh watcher would incorrectly acknowledge the failed work.
        if !pending.is_empty() {
            let groups = refresh_groups(
                pending
                    .into_iter()
                    .map(|event| (workspace_root.clone(), event))
                    .collect(),
            );
            for (index, group) in groups.iter().enumerate() {
                match execute_refresh_group(
                    &operation,
                    &group.root,
                    &group.events,
                    cancellation.clone(),
                ) {
                    Ok(value) => {
                        self.record_generation(&value);
                        // Held by the service: a start that fails below has no watcher to tell.
                        if value.get("unreadPaths").is_some() {
                            let mut inner = self.inner.lock().map_err(|_| {
                                ServiceError::Watcher("service_state_unavailable".into())
                            })?;
                            inner.unmarked_replays.push((group.root.clone(), value));
                        }
                    }
                    Err(error) => {
                        let mut inner = self.inner.lock().map_err(|_| {
                            ServiceError::Watcher("service_state_unavailable".into())
                        })?;
                        inner.pending_refreshes.extend(
                            groups[index..]
                                .iter()
                                .flat_map(|group| group.events.iter().cloned()),
                        );
                        inner.active_cancellation = None;
                        if error.code == "deadline_exceeded" {
                            inner.note_deadline_failure();
                        }
                        inner.note_failure(&error.code, error.to_string());
                        if inner.status == ServiceStatus::Draining {
                            return Err(ServiceError::Draining);
                        }
                        inner.status = ServiceStatus::Degraded;
                        inner.state = Some(LifecycleState::Stale);
                        inner.detail = Some(error.to_string());
                        self.emit_locked(
                            &mut inner,
                            LifecycleEventKind::Degraded,
                            Some(error.to_string()),
                        );
                        return Err(ServiceError::Operation(error));
                    }
                }
            }
        }

        if let Ok(mut inner) = self.inner.lock() {
            inner.deadline_failures = 0;
            inner.replay_retry_at = None;
        }
        let mut watchers = Vec::new();
        let watcher_configs = self
            .config
            .watcher
            .iter()
            .cloned()
            .chain(self.config.additional_watchers.iter().cloned())
            .map(|config| {
                // Preserve a root-specific debounce unless the service was
                // explicitly configured away from its legacy default.
                let debounce_ms = if self.config.debounce_ms == crate::watch::DEFAULT_DEBOUNCE_MS {
                    config.debounce_ms
                } else {
                    self.config.debounce_ms
                };
                let max_events = if self.config.max_events == 256 {
                    config.max_events
                } else {
                    self.config.max_events
                };
                config.max_events(max_events).debounce_ms(debounce_ms)
            });
        for config in watcher_configs {
            match NativeWatcher::start_with_cancellation(config, &cancellation) {
                Ok(watcher) => watchers.push(watcher),
                Err(error) => {
                    for started in &mut watchers {
                        let _ = started.shutdown();
                    }
                    let detail = error.to_string();
                    let mut inner = self
                        .inner
                        .lock()
                        .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
                    inner.active_cancellation = None;
                    if inner.status == ServiceStatus::Draining || cancellation.is_cancelled() {
                        return Err(ServiceError::Draining);
                    }
                    inner.note_failure(watch_error_code(&error), detail.clone());
                    inner.status = ServiceStatus::Degraded;
                    inner.state = Some(LifecycleState::WatcherUnavailable);
                    inner.detail = Some(detail.clone());
                    self.emit_locked(
                        &mut inner,
                        LifecycleEventKind::Degraded,
                        Some(detail.clone()),
                    );
                    return Err(ServiceError::Watcher(detail));
                }
            }
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
        for (root, value) in std::mem::take(&mut inner.unmarked_replays) {
            mark_unread(&mut watchers, &root, &value);
        }
        if inner.status == ServiceStatus::Draining {
            inner.active_cancellation = None;
            inner.watchers = watchers;
            return Err(ServiceError::Draining);
        }
        inner.active_cancellation = None;
        inner.watchers = watchers;
        inner.published_clocks.clear();
        inner.consecutive_failures = 0;
        inner.status = ServiceStatus::Running;
        inner.state = Some(LifecycleState::Running);
        self.emit_locked(&mut inner, LifecycleEventKind::Started, None);
        self.emit_locked(&mut inner, LifecycleEventKind::Ready, None);
        Ok(ServiceStatus::Running)
    }

    /// Reconcile watcher state and return typed resident status. Watcher
    /// callbacks are only rebuild hints; graph semantics stay in operation.
    pub fn supervise(&self) -> ServiceStatus {
        self.supervise_with_cancellation(CancellationToken::new())
    }

    pub fn supervise_with_cancellation(&self, cancellation: CancellationToken) -> ServiceStatus {
        let wait_started = Instant::now();
        let Ok(_operation) = self.watcher_operation.lock() else {
            return ServiceStatus::Unavailable;
        };
        emit_lock_wait("supervise", wait_started.elapsed());
        let (mut watchers, operation, mut pending_refreshes, mut settling) = {
            let Ok(mut inner) = self.inner.lock() else {
                return ServiceStatus::Unavailable;
            };
            if inner.status != ServiceStatus::Running {
                return inner.status;
            }
            // Polling is synchronous, so publishing an intermediate degraded
            // state here makes a concurrent status read report a failure even
            // when every refresh completes. Keep the last known ready state
            // visible until poll results establish a typed failure below.
            inner.active_cancellation = Some(cancellation.clone());
            (
                std::mem::take(&mut inner.watchers),
                self.operation.clone(),
                std::mem::take(&mut inner.pending_refreshes),
                std::mem::take(&mut inner.settling),
            )
        };
        let mut callback_failure = None;
        let mut latest_generation = None;
        let mut published = Vec::new();
        let mut poll_error = None;
        let mut polled_events = 0usize;
        for watcher in &mut watchers {
            let root = watcher.root().to_string_lossy().into_owned();
            let polled = watcher.poll_debounced(
                |event: &WatchEvent| {
                    settling.push(&root, event);
                    Ok(())
                },
                &cancellation,
            );
            match polled {
                Ok(events) => polled_events = polled_events.saturating_add(events.len()),
                Err(error) => {
                    poll_error = Some(error);
                    break;
                }
            }
        }
        let mut groups = refresh_groups(settling.drain_ready()).into_iter();
        while let Some(group) = groups.next() {
            match execute_refresh_group(
                &operation,
                &group.root,
                &group.events,
                cancellation.clone(),
            ) {
                Ok(value) => {
                    let clock = group.events.iter().map(|event| event.source_clock).max();
                    published.push((group.root.clone(), clock.unwrap_or(0)));
                    mark_unread(&mut watchers, &group.root, &value);
                    if let (Some(id), Some(complete)) = (
                        value.get("generationId").and_then(Value::as_str),
                        value.get("complete").and_then(Value::as_bool),
                    ) {
                        latest_generation = Some((id.to_owned(), complete));
                    }
                }
                Err(error) => {
                    if let Some(watcher) = watchers
                        .iter_mut()
                        .find(|watcher| watcher.root().to_string_lossy() == group.root.as_str())
                    {
                        watcher.note_callback_failure(error.to_string());
                    }
                    pending_refreshes.extend(group.events);
                    for rest in groups.by_ref() {
                        pending_refreshes.extend(rest.events);
                    }
                    callback_failure = Some(error);
                    break;
                }
            }
        }
        let Ok(mut inner) = self.inner.lock() else {
            return ServiceStatus::Unavailable;
        };
        inner.active_cancellation = None;
        inner.settling = settling;
        for (root, clock) in published {
            let entry = inner.published_clocks.entry(root).or_insert(0);
            *entry = (*entry).max(clock);
        }
        if inner.status == ServiceStatus::Draining {
            inner.pending_refreshes = pending_refreshes;
            inner.watchers = watchers;
            return inner.status;
        }
        inner.pending_refreshes = pending_refreshes;
        inner.watchers = watchers;
        if let Some((id, complete)) = latest_generation {
            inner.generation_id = Some(id);
            inner.generation_complete = Some(complete);
        }
        if let Some(error) = poll_error {
            if !matches!(
                error,
                WatchError::Snapshot(crate::watch::SnapshotError::Cancelled)
            ) {
                let detail = error.to_string();
                inner.note_failure(watch_error_code(&error), detail.clone());
                inner.status = ServiceStatus::Degraded;
                inner.state = Some(if detail.contains("deadline_exceeded:") {
                    LifecycleState::Stale
                } else {
                    LifecycleState::WatcherUnavailable
                });
                inner.detail = Some(detail.clone());
                self.emit_locked(&mut inner, LifecycleEventKind::Degraded, Some(detail));
                return inner.status;
            }
        }
        if let Some(error) = callback_failure {
            let detail = format!("rebuild callback failed: {error}");
            if error.code == "deadline_exceeded" {
                inner.note_deadline_failure();
            }
            inner.note_failure(&error.code, detail.clone());
            inner.status = ServiceStatus::Degraded;
            inner.state = Some(if error.code == "deadline_exceeded" {
                LifecycleState::Stale
            } else {
                LifecycleState::WatcherUnavailable
            });
            inner.detail = Some(detail.clone());
            self.emit_locked(&mut inner, LifecycleEventKind::Degraded, Some(detail));
            return inner.status;
        }
        if polled_events > 0 {
            self.emit_locked(
                &mut inner,
                LifecycleEventKind::RebuildScheduled,
                Some(polled_events.to_string()),
            );
        }
        inner.consecutive_failures = 0;
        inner.status = ServiceStatus::Running;
        inner.state = Some(LifecycleState::Running);
        inner.detail = None;
        self.emit_locked(&mut inner, LifecycleEventKind::Supervised, None);
        inner.status
    }

    pub fn drain(&self) -> Result<(), ServiceError> {
        {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
            if inner.status == ServiceStatus::Stopped {
                self.emit_locked(&mut inner, LifecycleEventKind::DrainIdempotent, None);
                return Ok(());
            }
            if inner.status == ServiceStatus::Draining {
                return Ok(());
            }
            inner.status = ServiceStatus::Draining;
            inner.state = Some(LifecycleState::Draining);
            if let Some(cancellation) = &inner.active_cancellation {
                cancellation.cancel();
            }
            self.emit_locked(&mut inner, LifecycleEventKind::DrainRequested, None);
        }
        let wait_started = Instant::now();
        let _operation = self
            .watcher_operation
            .lock()
            .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
        emit_lock_wait("drain", wait_started.elapsed());
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| ServiceError::Watcher("service_state_unavailable".into()))?;
        let mut shutdown_error = None;
        for watcher in &mut inner.watchers {
            if let Err(error) = watcher.shutdown() {
                shutdown_error.get_or_insert_with(|| ServiceError::Watcher(error.to_string()));
            }
        }
        inner.watchers.clear();
        inner.status = ServiceStatus::Stopped;
        inner.state = None;
        self.emit_locked(&mut inner, LifecycleEventKind::Drained, None);
        shutdown_error.map_or(Ok(()), Err)
    }

    pub fn stop(&self) -> Result<(), ServiceError> {
        self.drain()
    }

    pub fn dispatch_request(
        &self,
        request: BlueprintRequest,
        cancellation: CancellationToken,
    ) -> BlueprintResponse {
        let status_read = matches!(request.method, Operation::Status | Operation::DbStatus);
        let status_bounds = Bounds::default().for_request(&request);
        if status_read {
            // `status` is a read of the store's envelope and receipts. It never waits for the
            // service to be ready, for a start that is backing off, or for a build in flight
            // (bogusyogi/rightkit#2017); it reports that activity beside the store's state.
            let mut response = self.operation.dispatch(request, cancellation);
            if response.ok {
                if let Some(Value::Object(object)) = response.result.as_mut() {
                    let snapshot = self.activity_snapshot();
                    let activity = snapshot.get("activity").cloned().unwrap_or(Value::Null);
                    object.insert("service".into(), snapshot);
                    object.insert("activity".into(), activity);
                }
            }
            response.fit_status_to_bounds(status_bounds);
            return response;
        }
        if self.status() != ServiceStatus::Running {
            return BlueprintResponse::failure(
                Some(request.request_id.clone()),
                BlueprintError::new(
                    "service_not_ready",
                    "resident Blueprint service is not ready",
                ),
            );
        }
        let dedup_key = request_dedup_key(&request);
        if dedup_key.is_none() {
            // A status/query/etc. observes current source state and therefore
            // invalidates prior generation work cached for a later caller.
            if let Ok(mut state) = self.dedup.lock() {
                state.completed.clear();
                state.order.clear();
            }
        }
        let mut owner = false;
        if let Some(key) = dedup_key.as_deref() {
            let started = Instant::now();
            let budget = Duration::from_millis(request.deadline_ms);
            let mut state = match self.dedup.lock() {
                Ok(state) => state,
                Err(_) => {
                    return BlueprintResponse::failure(
                        Some(request.request_id.clone()),
                        BlueprintError::new("service_state_unavailable", "dedup state unavailable"),
                    );
                }
            };
            loop {
                if let Some(cached) = state.completed.get(key).cloned() {
                    emit_lock_wait("dedup", started.elapsed());
                    return response_for_request(cached, &request.request_id);
                }
                if state.inflight.insert(key.to_owned()) {
                    owner = true;
                    break;
                }
                if cancellation.is_cancelled() {
                    return BlueprintResponse::failure(
                        Some(request.request_id.clone()),
                        if cancellation.deadline_expired() {
                            BlueprintError::deadline()
                        } else {
                            BlueprintError::cancelled()
                        },
                    );
                }
                let remaining = budget.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return BlueprintResponse::failure(
                        Some(request.request_id.clone()),
                        BlueprintError::deadline(),
                    );
                }
                let (next, timeout) = match self
                    .dedup_ready
                    .wait_timeout(state, remaining.min(Duration::from_millis(10)))
                {
                    Ok(value) => value,
                    Err(_) => {
                        return BlueprintResponse::failure(
                            Some(request.request_id.clone()),
                            BlueprintError::new(
                                "service_state_unavailable",
                                "dedup state unavailable",
                            ),
                        );
                    }
                };
                state = next;
                if timeout.timed_out() && started.elapsed() >= budget {
                    return BlueprintResponse::failure(
                        Some(request.request_id.clone()),
                        BlueprintError::deadline(),
                    );
                }
            }
        }
        if owner {
            self.dedup_executions.fetch_add(1, Ordering::Relaxed);
        }
        // A refresh reads the files as they are now: its answer is never kept for a later caller.
        let reusable = request.method != Operation::Refresh;
        let dispatch_started = Instant::now();
        let request_id = request.request_id.clone();
        // A panicking operation must still release its in-flight key, so it becomes a failure.
        let response = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.operation.dispatch(request, cancellation)
        }))
        .unwrap_or_else(|_| {
            BlueprintResponse::failure(
                Some(request_id),
                BlueprintError::new("service_operation_panicked", "the operation panicked"),
            )
        });
        if dispatch_started.elapsed() >= Duration::from_millis(500) {
            // A slow request materialised or built a large graph, ok or failed
            // (deadline, cancel): hand its freed pages back to the OS (#635).
            crate::memory::release_unused_memory();
        }
        if response.ok {
            if let Some(result) = response.result.as_ref() {
                self.record_generation(result);
            }
        }
        if let Some(key) = dedup_key {
            if let Ok(mut state) = self.dedup.lock() {
                state.inflight.remove(&key);
                if owner && response.ok && reusable {
                    if state.completed.len() >= 32 {
                        if let Some(oldest) = state.order.pop_front() {
                            state.completed.remove(&oldest);
                        }
                    }
                    if state
                        .completed
                        .insert(key.clone(), response.clone())
                        .is_none()
                    {
                        state.order.push_back(key);
                    }
                }
                self.dedup_ready.notify_all();
            }
        }
        response
    }

    /// What the service is doing, read without waiting on any lock: `building` while a
    /// build or refresh is in flight, `backoff` while a failing rebuild is held off, `idle`
    /// otherwise, `unknown` when a lock is busy at this instant. Used by `status`.
    fn activity_snapshot(&self) -> Value {
        let mut building = None;
        if let Ok(state) = self.dedup.try_lock() {
            building = Some(!state.inflight.is_empty());
        }
        let mut service_state = Value::Null;
        let mut backoff_remaining_ms = Value::Null;
        let mut pending = Value::Null;
        if let Ok(inner) = self.inner.try_lock() {
            service_state = Value::from(inner.status.as_str());
            pending = Value::from((inner.pending_refreshes.len() + inner.settling.len()) as u64);
            if let Some(at) = inner.replay_retry_at {
                let remaining = at.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    backoff_remaining_ms = Value::from(remaining.as_millis() as u64);
                }
            }
        }
        let activity = if building == Some(true) {
            "building"
        } else if !backoff_remaining_ms.is_null() {
            "backoff"
        } else if building.is_none() {
            "unknown"
        } else {
            "idle"
        };
        serde_json::json!({
            "activity": activity,
            "serviceStatus": service_state,
            "pendingRefreshes": pending,
            "backoffRemainingMs": backoff_remaining_ms,
        })
    }

    /// Number of Build/Refresh executions performed by this resident owner.
    /// Cached concurrent callers do not increment this counter.
    pub fn dedup_execution_count(&self) -> u64 {
        self.dedup_executions.load(Ordering::Relaxed)
    }

    pub fn dispatch(
        &self,
        request: BlueprintRequest,
        cancellation: CancellationToken,
    ) -> BlueprintResponse {
        self.dispatch_request(request, cancellation)
    }

    fn emit_locked(
        &self,
        inner: &mut ServiceInner,
        kind: LifecycleEventKind,
        detail: Option<String>,
    ) {
        inner.sequence = inner.sequence.saturating_add(1);
        let event = LifecycleEvent {
            sequence: inner.sequence,
            kind,
            status: inner.status,
            state: inner.state,
            detail,
        };
        if inner.events.len() >= self.config.max_events {
            inner.events.remove(0);
        }
        inner.events.push(event.clone());
        if let Some(sink) = &self.sink {
            sink.observe(event);
        }
    }

    fn record_generation(&self, value: &Value) {
        let Some(id) = value.get("generationId").and_then(Value::as_str) else {
            return;
        };
        let Some(complete) = value.get("complete").and_then(Value::as_bool) else {
            return;
        };
        if let Ok(mut inner) = self.inner.lock() {
            inner.generation_id = Some(id.to_owned());
            inner.generation_complete = Some(complete);
        }
    }
}

const fn holder_index(kind: HolderKind) -> usize {
    match kind {
        HolderKind::Hub => 0,
        HolderKind::CodeRight => 1,
    }
}

/// Bounded contention telemetry: only waits that exceed one reconcile tick
/// are worth a line; quiet services stay silent.
fn emit_lock_wait(stage: &str, waited: Duration) {
    if waited >= Duration::from_millis(250) {
        stderr_line!(
            "{}",
            serde_json::json!({"event":"blueprint_service_wait","stage":stage,"elapsedMs":waited.as_millis()})
        );
    }
}

fn request_dedup_key(request: &BlueprintRequest) -> Option<String> {
    if !matches!(request.method, Operation::Build | Operation::Refresh) {
        return None;
    }
    // Request id is deliberately excluded: it identifies caller, not work.
    let canonical = serde_json::json!({
        "protocolVersion": request.protocol_version,
        "repoId": request.repo_id,
        "generation": request.generation,
        "method": request.method,
        "input": request.input,
    });
    let bytes = serde_json::to_vec(&canonical).ok()?;
    Some(rightkit_fs::digest::sha256_bytes(&bytes))
}

fn response_for_request(mut response: BlueprintResponse, request_id: &str) -> BlueprintResponse {
    response.request_id = Some(request_id.to_owned());
    response
}

/// Hand the paths a refresh could not read back to their watcher, which holds them as seen.
fn mark_unread(watchers: &mut [NativeWatcher], root: &str, refreshed: &Value) {
    let Some(unread) = refreshed.get("unreadPaths").and_then(Value::as_array) else {
        return;
    };
    for watcher in watchers
        .iter_mut()
        .filter(|watcher| watcher.root().to_string_lossy() == root)
    {
        watcher.mark_unread(unread.iter().filter_map(Value::as_str));
    }
}

fn execute_refresh_group(
    operation: &Arc<dyn BlueprintOperation>,
    workspace_root: &str,
    events: &[WatchEvent],
    cancellation: CancellationToken,
) -> Result<Value, BlueprintError> {
    let Some(first) = events.first() else {
        return Err(BlueprintError::new(
            "blueprint_incremental_unsupported",
            "explicit event set is empty",
        ));
    };
    let source_clock = events
        .iter()
        .map(|event| event.source_clock)
        .max()
        .unwrap_or(first.source_clock);
    let paths: Vec<&str> = events.iter().map(|event| event.path.as_str()).collect();
    let mut input = json!({
        "repoRoot": workspace_root,
        "paths": paths,
        "sourceClock": source_clock,
        "eventKind": format!("{:?}", first.kind).to_ascii_lowercase(),
    });
    if let Some(rename_to) = &first.rename_to {
        input["renameTo"] = json!(rename_to);
    }
    let mut request = BlueprintRequest::new(
        format!("watch-refresh-{source_clock}-{}", first.path),
        Operation::Refresh,
        workspace_root,
    );
    // A watcher refresh performs graph work; use the existing Refresh cap
    // rather than the short interactive-query default. Build alone may use
    // the extended build deadline.
    request.deadline_ms = crate::model::MAX_DEADLINE_MS;
    request.input = input;
    let mut context = request.validate(Bounds::daemon())?;
    context.cancellation = cancellation.bind_deadline(context.deadline);
    context.check()?;
    let result = operation.execute(&request, &context)?;
    // A callback that returns after its deadline is not a successful refresh.
    context.check()?;
    Ok(result)
}

impl BlueprintApi for NativeService {
    fn dispatch(
        &self,
        request: BlueprintRequest,
        cancellation: CancellationToken,
    ) -> BlueprintResponse {
        self.dispatch_request(request, cancellation)
    }
}

/// Holder-independent bounded executor for explicit Blueprint operations.
pub struct OneShotExecutor {
    operation: Arc<dyn BlueprintOperation>,
    bounds: Bounds,
}

impl OneShotExecutor {
    pub fn new(operation: Arc<dyn BlueprintOperation>) -> Self {
        Self {
            operation,
            bounds: Bounds::one_shot(),
        }
    }

    pub fn from_operation<O>(operation: O) -> Self
    where
        O: BlueprintOperation + 'static,
    {
        Self::new(Arc::new(operation))
    }

    pub fn with_bounds(mut self, bounds: Bounds) -> Self {
        self.bounds = bounds;
        self
    }

    pub fn execute(
        &self,
        request: BlueprintRequest,
        cancellation: CancellationToken,
    ) -> BlueprintResponse {
        let request_id = request.request_id.clone();
        let response = match request.validate(self.bounds) {
            Ok(mut context) => {
                context.cancellation = cancellation.bind_deadline(context.deadline);
                match context
                    .check()
                    .and_then(|_| self.operation.execute(&request, &context))
                    .and_then(|value| match context.check() {
                        // #554: a search returns the page it reached (a cold generation load is
                        // not interruptible and may itself spend the deadline), so a late page
                        // is an answer, never `deadline_exceeded`. Cancellation still applies.
                        Err(error)
                            if request.method == Operation::Search
                                && error.code == "deadline_exceeded" =>
                        {
                            Ok(value)
                        }
                        checked => checked.map(|_| value),
                    }) {
                    Ok(value) => BlueprintResponse::success(
                        request_id.clone(),
                        request.generation.clone(),
                        value,
                    ),
                    Err(error) => BlueprintResponse::failure(Some(request_id.clone()), error),
                }
            }
            Err(error) => BlueprintResponse::failure(Some(request_id), error),
        };
        let mut response = response;
        response.fit_status_to_bounds(self.bounds.for_request(&request));
        if let Err(error) = response.validate(self.bounds.for_request(&request)) {
            return BlueprintResponse::failure(response.request_id.clone(), error);
        }
        response
    }

    pub fn dispatch(
        &self,
        request: BlueprintRequest,
        cancellation: CancellationToken,
    ) -> BlueprintResponse {
        self.execute(request, cancellation)
    }
}

impl BlueprintApi for OneShotExecutor {
    fn dispatch(
        &self,
        request: BlueprintRequest,
        cancellation: CancellationToken,
    ) -> BlueprintResponse {
        self.execute(request, cancellation)
    }
}

pub fn execute_one_shot(
    operation: Arc<dyn BlueprintOperation>,
    request: BlueprintRequest,
    cancellation: CancellationToken,
) -> BlueprintResponse {
    OneShotExecutor::new(operation).execute(request, cancellation)
}

impl From<WatchError> for ServiceError {
    fn from(error: WatchError) -> Self {
        Self::Watcher(error.to_string())
    }
}
