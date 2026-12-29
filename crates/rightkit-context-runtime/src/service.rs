//! Console-free Windows entrypoint for the installed resident service. No shell wrapper or
//! visible console host sits between its lifecycle owner and the resident service.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use rightkit_repo_graph::{
    BlueprintRequest, CancellationToken, NativeService, Operation, ServiceConfig, ServiceStatus,
};

const RESIDENT_SUPERVISOR_STOP_TIMEOUT: Duration = Duration::from_secs(5);

struct BackgroundCancellationEpoch {
    blueprint: CancellationToken,
    ledger: tokio_util::sync::CancellationToken,
}

impl BackgroundCancellationEpoch {
    fn fresh() -> Self {
        Self {
            blueprint: CancellationToken::new(),
            ledger: tokio_util::sync::CancellationToken::new(),
        }
    }
}

#[derive(Clone)]
pub struct LifecycleControl {
    admission_open: Arc<AtomicBool>,
    background_authority: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    background_cancellation: Arc<Mutex<BackgroundCancellationEpoch>>,
    shutdown_cancellation: tokio_util::sync::CancellationToken,
    command: Arc<Mutex<Option<String>>>,
    failure: Arc<Mutex<Option<String>>>,
    /// Waits that a drain must cut short (see `new_wake`).
    wakes: Arc<Mutex<Vec<crate::wake::Wake>>>,
}

impl Default for LifecycleControl {
    fn default() -> Self {
        Self {
            admission_open: Arc::new(AtomicBool::new(true)),
            background_authority: Arc::new(AtomicBool::new(false)),
            shutdown_requested: Arc::new(AtomicBool::new(false)),
            background_cancellation: Arc::new(Mutex::new(BackgroundCancellationEpoch::fresh())),
            shutdown_cancellation: tokio_util::sync::CancellationToken::new(),
            command: Arc::new(Mutex::new(None)),
            failure: Arc::new(Mutex::new(None)),
            wakes: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl LifecycleControl {
    /// A wait that `request_drain` closes, so a loop blocked on it stops at once instead of
    /// waiting out its backstop. Already closed when the drain has begun.
    pub(crate) fn new_wake(&self) -> crate::wake::Wake {
        let wake = crate::wake::Wake::new();
        if let Ok(mut wakes) = self.wakes.lock() {
            // Drop wakes whose loop has ended (only this list still holds them).
            wakes.retain(|held| held.is_shared());
            wakes.push(wake.clone());
        }
        if self.shutdown_requested() {
            wake.close();
        }
        wake
    }

    pub fn admission_open(&self) -> bool {
        self.admission_open.load(Ordering::Acquire)
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::Acquire)
    }

    /// Descendant work observes engine drain without owning engine lifetime.
    pub(crate) fn cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.shutdown_cancellation.child_token()
    }

    /// Background work (watcher, refresh, indexers) is authorized for the
    /// whole life of the resident and drains only with the engine.
    pub fn background_authority_open(&self) -> bool {
        if self.background_cancellation.is_poisoned() {
            self.background_authority.store(false, Ordering::Release);
            return false;
        }
        self.background_authority.load(Ordering::Acquire)
    }

    pub(crate) fn background_cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.background_cancellation
            .lock()
            .map(|epoch| epoch.ledger.child_token())
            .unwrap_or_else(|_| {
                let token = tokio_util::sync::CancellationToken::new();
                token.cancel();
                token
            })
    }

    pub(crate) fn background_blueprint_cancellation_token(&self) -> CancellationToken {
        self.background_cancellation
            .lock()
            .map(|epoch| epoch.blueprint.clone())
            .unwrap_or_else(|_| {
                let token = CancellationToken::new();
                token.cancel();
                token
            })
    }

    pub fn grant_background(&self, reason: &str) {
        if self.shutdown_requested() {
            return;
        }
        let Ok(mut token) = self.background_cancellation.lock() else {
            self.background_authority.store(false, Ordering::Release);
            return;
        };
        if self.shutdown_requested() {
            return;
        }
        let was_open = self.background_authority.load(Ordering::Acquire);
        if !was_open {
            *token = BackgroundCancellationEpoch::fresh();
            self.background_authority.store(true, Ordering::Release);
            emit_lifecycle("background_authority_granted", Some(reason));
            drop(token);
            self.notify_wakes();
        }
    }

    pub fn drain_background(&self, reason: &str) {
        let Ok(token) = self.background_cancellation.lock() else {
            self.background_authority.store(false, Ordering::Release);
            return;
        };
        let was_open = self.background_authority.swap(false, Ordering::AcqRel);
        if was_open {
            token.blueprint.cancel();
            token.ledger.cancel();
            emit_lifecycle("background_authority_drained", Some(reason));
            drop(token);
            self.notify_wakes();
        }
    }

    /// Signals every registered wait that authority changed, so it re-evaluates now.
    fn notify_wakes(&self) {
        if let Ok(wakes) = self.wakes.lock() {
            for wake in wakes.iter() {
                wake.notify();
            }
        }
    }

    pub fn request_drain(&self, command: Option<&str>) {
        if let Some(command) = command {
            if let Ok(mut current) = self.command.lock() {
                if current.is_none() {
                    *current = Some(command.to_string());
                }
            }
        }
        self.admission_open.store(false, Ordering::Release);
        let first_drain = !self.shutdown_requested.swap(true, Ordering::AcqRel);
        match self.background_cancellation.lock() {
            Ok(token) => {
                self.background_authority.store(false, Ordering::Release);
                token.blueprint.cancel();
                token.ledger.cancel();
            }
            Err(_) => self.background_authority.store(false, Ordering::Release),
        }
        self.shutdown_cancellation.cancel();
        if let Ok(wakes) = self.wakes.lock() {
            for wake in wakes.iter() {
                wake.close();
            }
        }
        if first_drain {
            let reason = self
                .command()
                .or_else(|| self.failure())
                .unwrap_or_else(|| "unspecified".to_string());
            emit_lifecycle("drain_requested", Some(&reason));
        }
    }

    pub fn fail(&self, reason: impl Into<String>) {
        if let Ok(mut failure) = self.failure.lock() {
            if failure.is_none() {
                *failure = Some(reason.into());
            }
        }
        self.request_drain(None);
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.lock().ok().and_then(|value| value.clone())
    }

    pub fn command(&self) -> Option<String> {
        self.command.lock().ok().and_then(|value| value.clone())
    }
}

static LIFECYCLE_CONTROL: OnceLock<RwLock<LifecycleControl>> = OnceLock::new();
static RESIDENT_ENGINE_ACTIVE: AtomicBool = AtomicBool::new(false);

const RESIDENT_SNAPSHOT_MAX_BYTES: u64 = 512 * 1024 * 1024;

const RESIDENT_SNAPSHOT_INTERVAL_MS: u64 = 5_000;

const RESIDENT_HEALTHY_SNAPSHOT_INTERVAL_MS: u64 = 30_000;

const RESIDENT_REFRESH_DEFERRED: &str = "blueprint_incremental_deferred_memory_budget";

struct ResidentRepo {
    root: String,
    service: Arc<NativeService>,
    generation_id: String,
    generation_complete: bool,
    rebuild_due: bool,
}

impl ResidentRepo {
    fn watched(&self) -> bool {
        !self.rebuild_due && self.service.status() == ServiceStatus::Running
    }
}

struct ResidentBlueprintState {
    repos: Vec<ResidentRepo>,
    enrolled_repo_count: u64,
    registry_error: Option<String>,
    cancellation: CancellationToken,
    build_failures: std::collections::HashMap<String, (u32, Instant)>,
    build_failure_reasons: std::collections::HashMap<String, String>,
    oversized: std::collections::HashMap<String, (u64, String)>,
    skipped_roots: std::collections::BTreeMap<String, String>,
    initialization_completed: bool,
    supervisor_stage: Arc<Mutex<String>>,
    watcher_panics: u64,
    last_watcher_panic: Option<String>,
}

fn set_supervisor_stage(stage: &Arc<Mutex<String>>, value: &str) {
    if let Ok(mut current) = stage.lock() {
        *current = value.to_owned();
    }
}

fn supervisor_stage(stage: &Arc<Mutex<String>>) -> String {
    stage
        .lock()
        .map(|current| current.clone())
        .unwrap_or_else(|_| "unknown".to_owned())
}

fn retry_cooldown(attempts: u32) -> Duration {
    let policy = rightkit_sync::BackoffPolicy {
        base_secs: 900.0,
        max_secs: 3_600.0,
        pending_floor_secs: 0.0,
    };
    Duration::from_secs_f64(policy.delay_secs(attempts, None))
}

fn retry_due(
    failures: &std::collections::HashMap<String, (u32, Instant)>,
    key: &str,
    now: Instant,
) -> bool {
    match failures.get(key) {
        Some((attempts, last)) => now.saturating_duration_since(*last) >= retry_cooldown(*attempts),
        None => true,
    }
}

/// On-disk Blueprint retry memory (#435). A relaunch used to forget every failing and
/// over-limit root, so each start repeated a full read and digest of each one. Wall-clock times
/// are stored because `Instant` does not survive the process.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlueprintRetryRecord {
    #[serde(default)]
    build_failures: std::collections::BTreeMap<String, RetryFailureRecord>,
    #[serde(default)]
    oversized: std::collections::BTreeMap<String, OversizedRecord>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetryFailureRecord {
    attempts: u32,
    last_failure_unix_ms: u64,
    #[serde(default, rename = "reasonV1")]
    reason: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OversizedRecord {
    limit: u64,
    reason: String,
}

type RetryMaps = (
    std::collections::HashMap<String, (u32, Instant)>,
    std::collections::HashMap<String, String>,
    std::collections::HashMap<String, (u64, String)>,
);

fn blueprint_retry_path() -> PathBuf {
    crate::paths::state_root()
        .join("runtime")
        .join("blueprint-retry.json")
}

fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn short_failure_reason(error: &str) -> String {
    error.chars().take(300).collect()
}

fn load_blueprint_retry() -> RetryMaps {
    let path = blueprint_retry_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return Default::default(),
    };
    let record = match serde_json::from_str::<BlueprintRetryRecord>(&text) {
        Ok(record) => record,
        Err(error) => {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_blueprint_retry_state",
                "stage": "unreadable",
                "error": error.to_string()
            }));
            return Default::default();
        }
    };
    let now_ms = unix_ms_now();
    let now = Instant::now();
    let mut reasons = std::collections::HashMap::new();
    let failures = record
        .build_failures
        .into_iter()
        .map(|(root, failure)| {
            let age = Duration::from_millis(now_ms.saturating_sub(failure.last_failure_unix_ms));
            let last = now.checked_sub(age).unwrap_or(now);
            let reason = if failure.reason.trim().is_empty() {
                "Previous failure reason unavailable after restart".to_owned()
            } else {
                short_failure_reason(&failure.reason)
            };
            reasons.insert(root.clone(), reason);
            (root, (failure.attempts, last))
        })
        .collect();
    let oversized = record
        .oversized
        .into_iter()
        .map(|(root, entry)| (root, (entry.limit, entry.reason)))
        .collect();
    (failures, reasons, oversized)
}

fn save_blueprint_retry(state: &ResidentBlueprintState) {
    let now_ms = unix_ms_now();
    let now = Instant::now();
    let record = BlueprintRetryRecord {
        build_failures: state
            .build_failures
            .iter()
            .map(|(root, (attempts, last))| {
                let age_ms = now.saturating_duration_since(*last).as_millis() as u64;
                (
                    root.clone(),
                    RetryFailureRecord {
                        attempts: *attempts,
                        last_failure_unix_ms: now_ms.saturating_sub(age_ms),
                        reason: state
                            .build_failure_reasons
                            .get(root)
                            .cloned()
                            .unwrap_or_default(),
                    },
                )
            })
            .collect(),
        oversized: state
            .oversized
            .iter()
            .map(|(root, (limit, reason))| {
                (
                    root.clone(),
                    OversizedRecord {
                        limit: *limit,
                        reason: reason.clone(),
                    },
                )
            })
            .collect(),
    };
    let path = blueprint_retry_path();
    let Ok(bytes) = serde_json::to_vec_pretty(&record) else {
        return;
    };
    let options = rightkit_fs::AtomicOptions {
        create_parents: true,
        ..Default::default()
    };
    let written = rightkit_fs::atomic_write_with(&path, options, |file| file.write_all(&bytes));
    if let Err(error) = written {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "resident_blueprint_retry_state",
            "stage": "save_failed",
            "error": error.to_string()
        }));
    }
}

struct ResidentBlueprint {
    state: Arc<Mutex<ResidentBlueprintState>>,
    lifecycle: LifecycleControl,
    supervisor: Option<std::thread::JoinHandle<()>>,
    ledger_supervisor: Option<std::thread::JoinHandle<()>>,
}

static RESIDENT_BLUEPRINT: OnceLock<Mutex<Option<ResidentBlueprint>>> = OnceLock::new();

pub fn start_resident_blueprint() -> Result<(), String> {
    crate::paths::install_blueprint_state_root();
    let slot = RESIDENT_BLUEPRINT.get_or_init(|| Mutex::new(None));
    let mut current = slot
        .lock()
        .map_err(|_| "resident Blueprint state unavailable".to_string())?;
    if let Some(existing) = current.as_mut() {
        let running = existing
            .state
            .lock()
            .map(|state| {
                (state.enrolled_repo_count == 0
                    || state.repos.len() == state.enrolled_repo_count as usize)
                    && state
                        .repos
                        .iter()
                        .all(|repo| repo.service.status() == ServiceStatus::Running)
            })
            .unwrap_or(false);
        if running {
            return Ok(());
        }
        existing.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT)?;
    }
    current.take();
    crate::sensor_hub::start(crate::sensor_hub::SensorHost {
        build: crate::paths::HOST_BUILD,
        complete_file: crate::blueprint_wire::complete_file,
        routed_label: crate::paths::ROUTED_CHECK_LABEL,
    });
    let registry =
        crate::authorization::load_installation_registry().map_err(|error| error.to_string())?;
    let (roots, skipped_roots) = enrolled_roots(&registry)?;
    emit_skipped_root_events(&skipped_roots);
    let cancellation = CancellationToken::new();
    let supervisor_stage = Arc::new(Mutex::new(String::from("startup")));
    let enrolled_repo_count = roots.len() as u64;
    let (build_failures, build_failure_reasons, oversized) = load_blueprint_retry();
    let state = Arc::new(Mutex::new(ResidentBlueprintState {
        enrolled_repo_count,
        repos: Vec::new(),
        registry_error: None,
        cancellation,
        build_failures,
        build_failure_reasons,
        oversized,
        skipped_roots,
        initialization_completed: false,
        supervisor_stage: Arc::clone(&supervisor_stage),
        watcher_panics: 0,
        last_watcher_panic: None,
    }));
    let lifecycle = lifecycle_control();
    let supervised = Arc::clone(&state);
    let supervisor_lifecycle = lifecycle.clone();
    let supervisor = std::thread::Builder::new()
        .name("membrane-blueprint-resident-watcher".into())
        .spawn(move || {
            crate::lifecycle_log::emit(serde_json::json!({"event":"resident_blueprint_initialization", "stage":"started", "enrolledRepoCount": enrolled_repo_count}));
            let wake = supervisor_lifecycle.new_wake();
            let mut panics_in_a_row: u32 = 0;
            loop {
                let started = Instant::now();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut idle_wait = RESIDENT_SUPERVISE_MIN;
                    let mut last_fingerprint = String::new();
                    let mut last_registry_stat: Option<(std::time::SystemTime, u64)> = None;
                    let mut last_reconcile_at: Option<Instant> = None;
                    let mut authority_was_open = false;
                    let registry_path = crate::authorization::default_registry_path();
                    let start_registry_watch = || {
                        let path = registry_path.as_ref()?;
                        let dir = path.parent()?.to_path_buf();
                        let name = path.file_name()?.to_str()?.to_owned();
                        crate::wake::watch_dir_into(&dir, move |file| file.starts_with(&name), &wake)
                    };
                    let mut registry_watch = start_registry_watch();
                    while !supervisor_lifecycle.shutdown_requested() {
                        if !registry_watch.as_ref().is_some_and(|watch| watch.is_live()) {
                            registry_watch = start_registry_watch();
                        }
                        if supervisor_lifecycle.background_authority_open() {
                            set_supervisor_stage(&supervisor_stage, "supervise");
                            if !supervise_resident_repositories(
                                &supervised,
                                supervisor_lifecycle.background_blueprint_cancellation_token(),
                            ) {
                                break;
                            }
                            crate::sensor_hub::tick();
                            let stat = registry_file_stat();
                            let settled = resident_is_settled(&supervised);
                            let skip = settled
                                && authority_was_open
                                && stat.is_some()
                                && stat == last_registry_stat
                                && last_reconcile_at.is_some_and(|at| at.elapsed() < RESIDENT_RECONCILE_MAX);
                            if !skip {
                                set_supervisor_stage(&supervisor_stage, "reconcile");
                                reconcile_resident_repositories(
                                    &supervised,
                                    &supervisor_stage,
                                    supervisor_lifecycle.background_blueprint_cancellation_token(),
                                );
                                last_registry_stat = stat;
                                last_reconcile_at = Some(Instant::now());
                            }
                            authority_was_open = true;
                        } else {
                            authority_was_open = false;
                            set_supervisor_stage(&supervisor_stage, "holder_drain");
                            drain_resident_repositories(&supervised);
                        }
                        set_supervisor_stage(&supervisor_stage, "idle");
                        let fingerprint = resident_state_fingerprint(&supervised);
                        if fingerprint == last_fingerprint {
                            idle_wait = (idle_wait * 2).min(RESIDENT_SUPERVISE_MAX);
                        } else {
                            idle_wait = RESIDENT_SUPERVISE_MIN;
                            last_fingerprint = fingerprint;
                        }
                        let registry_watched = registry_watch.as_ref().is_some_and(|watch| watch.is_live());
                        let wait_for = if registry_watched
                            && (!supervisor_lifecycle.background_authority_open()
                                || resident_is_settled(&supervised)
                                || resident_is_waiting(&supervised))
                        {
                            crate::wake::BACKSTOP
                        } else {
                            idle_wait
                        };
                        sleep_until_or_shutdown(&wake, wait_for);
                    }
                }));
                let Err(payload) = outcome else {
                    break;
                };
                if started.elapsed() >= RESIDENT_PANIC_STREAK_RESET {
                    panics_in_a_row = 0;
                }
                panics_in_a_row = panics_in_a_row.saturating_add(1);
                let backoff = resident_panic_backoff(panics_in_a_row);
                record_resident_watcher_panic(&supervised, &supervisor_stage, payload.as_ref(), backoff);
                sleep_until_or_shutdown(&wake, backoff);
                if supervisor_lifecycle.shutdown_requested() {
                    break;
                }
            }
            crate::lifecycle_log::emit(serde_json::json!({"event":"resident_blueprint_initialization", "stage":"stopped"}));
            crate::sensor_hub::shutdown();
            drain_resident_repositories(&supervised);
        })
        .map_err(|error| {
            drain_resident_repositories(&state);
            format!("resident Blueprint supervisor unavailable: {error}")
        })?;
    let ledger_supervised = Arc::clone(&state);
    let ledger_lifecycle = lifecycle.clone();
    let ledger_supervisor = std::thread::Builder::new()
        .name("membrane-ledger-maintenance".into())
        .spawn(move || {
            let wake = ledger_lifecycle.new_wake();
            let mut next_at = Instant::now();
            let mut owner_retry_at = Instant::now();
            while !ledger_lifecycle.shutdown_requested() {
                if ledger_lifecycle.background_authority_open() {
                    if crate::ledger::service::owner_status().0 != "open"
                        && Instant::now() >= owner_retry_at
                    {
                        owner_retry_at = Instant::now() + LEDGER_OWNER_RETRY_INTERVAL;
                        match crate::ledger::service::install_owner_attempt() {
                            Ok(()) => {
                                next_at = Instant::now();
                                crate::lifecycle_log::emit(serde_json::json!({
                                    "event": "resident_ledger_owner",
                                    "stage": "open",
                                }));
                            }
                            Err(error) => crate::lifecycle_log::emit(serde_json::json!({
                                "event": "resident_ledger_owner",
                                "stage": "retrying",
                                "error": error,
                            })),
                        }
                    }
                    if Instant::now() >= next_at {
                        reconcile_resident_ledger(&ledger_supervised, &ledger_lifecycle);
                        reconcile_resident_transcripts(&ledger_lifecycle);
                        next_at = Instant::now() + LEDGER_MAINTENANCE_INTERVAL;
                    }
                }
                let wait_for = if ledger_lifecycle.background_authority_open() {
                    next_at
                        .saturating_duration_since(Instant::now())
                        .clamp(Duration::from_millis(1), crate::wake::BACKSTOP)
                } else {
                    crate::wake::BACKSTOP
                };
                sleep_until_or_shutdown(&wake, wait_for);
            }
        });
    let ledger_supervisor = match ledger_supervisor {
        Ok(thread) => thread,
        Err(error) => {
            if let Ok(state) = state.lock() {
                state.cancellation.cancel();
            }
            lifecycle.request_drain(Some("ledger_supervisor_spawn_failed"));
            if supervisor.join().is_err() {
                stderr_line!("resident Ledger supervisor panicked");
            }
            drain_resident_repositories(&state);
            return Err(format!("resident Ledger maintenance unavailable: {error}"));
        }
    };
    *current = Some(ResidentBlueprint {
        state,
        lifecycle,
        supervisor: Some(supervisor),
        ledger_supervisor: Some(ledger_supervisor),
    });
    Ok(())
}

fn enrolled_roots(
    registry: &crate::authorization::InstallationRegistryV1,
) -> Result<(Vec<PathBuf>, std::collections::BTreeMap<String, String>), String> {
    let mut roots = Vec::new();
    let mut skipped = std::collections::BTreeMap::new();
    for binding in registry.bindings() {
        match PathBuf::from(&binding.root).canonicalize() {
            Ok(root) if root.is_dir() => roots.push(root),
            Ok(root) => {
                skipped.insert(
                    root.to_string_lossy().into_owned(),
                    "not_a_directory".into(),
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                skipped.insert(binding.root.clone(), "missing".into());
            }
            Err(error) => {
                skipped.insert(binding.root.clone(), format!("unavailable: {error}"));
            }
        }
    }
    roots.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
    roots.dedup();
    Ok((roots, skipped))
}

fn emit_skipped_root_events(skipped: &std::collections::BTreeMap<String, String>) {
    for (root, reason) in skipped {
        emit_skipped_root_event(root, reason);
    }
}

fn emit_skipped_root_event(root: &str, detail: &str) {
    let (reason, error) = detail
        .strip_prefix("unavailable: ")
        .map_or((detail, None), |error| ("unavailable", Some(error)));
    let mut event = serde_json::json!({
        "event": "resident_blueprint_enrollment_skipped",
        "reason": reason,
        "root": root
    });
    if let Some(error) = error {
        event["error"] = serde_json::Value::String(error.to_string());
    }
    crate::lifecycle_log::emit(event);
}

fn record_skipped_root_transitions(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    skipped: &std::collections::BTreeMap<String, String>,
    available_roots: &[PathBuf],
) {
    let Ok(mut state) = state.lock() else { return };
    let (new_or_changed, recovered) = skipped_root_transitions(&state.skipped_roots, skipped);
    let new_or_changed = new_or_changed
        .into_iter()
        .map(|(root, reason)| (root.clone(), reason.clone()))
        .collect::<Vec<_>>();
    let recovered = recovered
        .into_iter()
        .filter(|root| {
            available_roots
                .iter()
                .any(|candidate| candidate.to_string_lossy() == root.as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    state.skipped_roots = skipped.clone();
    drop(state);
    for (root, reason) in new_or_changed {
        emit_skipped_root_event(&root, &reason);
    }
    for root in recovered {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "resident_blueprint_enrollment_recovered",
            "root": root
        }));
    }
}

fn skipped_root_transitions<'a>(
    previous: &'a std::collections::BTreeMap<String, String>,
    current: &'a std::collections::BTreeMap<String, String>,
) -> (Vec<(&'a String, &'a String)>, Vec<&'a String>) {
    let changed = current
        .iter()
        .filter(|(root, reason)| previous.get(*root) != Some(*reason))
        .collect();
    let recovered = previous
        .keys()
        .filter(|root| !current.contains_key(*root))
        .collect();
    (changed, recovered)
}

fn move_foreign_owned_graph_sidecars_aside(root: &Path) {
    let db = rightkit_repo_graph::graph_dir::graph_db_path(root);
    let Some(db_name) = db.file_name().map(std::ffi::OsString::from) else {
        return;
    };
    let stamp = unix_ms_now() / 1000;
    for suffix in ["-wal", "-shm"] {
        let mut name = db_name.clone();
        name.push(suffix);
        let sidecar = db.with_file_name(&name);
        if !matches!(
            rightkit_fs::restrict_owner_only(&sidecar),
            Err(rightkit_fs::FsError::NotOwned(_))
        ) {
            continue;
        }
        let mut aside_name = name;
        aside_name.push(format!(".admin-owned-{stamp}"));
        let aside = db.with_file_name(aside_name);
        let outcome = rightkit_fs::publish_file_with(
            &sidecar,
            &aside,
            rightkit_fs::AtomicWriteOptions {
                durable: false,
                ..rightkit_fs::AtomicWriteOptions::default()
            },
        );
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "resident_blueprint_graph_sidecar_repair",
            "stage": if outcome.is_ok() { "completed" } else { "failed" },
            "root": root,
            "path": sidecar,
            "movedTo": aside,
            "error": outcome.err().map(|error| error.to_string()),
        }));
    }
}

fn dispatch_resident_build(
    service: &NativeService,
    build: BlueprintRequest,
    parent: &CancellationToken,
) -> Result<rightkit_repo_graph::BlueprintResponse, String> {
    use rightkit_repo_graph::memory::MEMBRANE_FOOTPRINT_CAP_BYTES;
    use std::sync::mpsc::{self, RecvTimeoutError};

    let pid =
        std::num::NonZeroU32::new(std::process::id()).ok_or("resident process id unavailable")?;
    let check = || -> Result<(), String> {
        if parent.is_cancelled() {
            return Err("resident Blueprint startup cancelled".into());
        }
        let bytes = rightkit_child_process::process_usage_of(pid)
            .map_err(|error| format!("resident Blueprint footprint unavailable: {error}"))?
            .usage
            .footprint_bytes;
        if bytes > MEMBRANE_FOOTPRINT_CAP_BYTES {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_blueprint_build_pressure",
                "footprintBytes": bytes,
                "limitBytes": MEMBRANE_FOOTPRINT_CAP_BYTES,
            }));
            return Err(format!(
                "resident Blueprint build stopped at {bytes} bytes (limit {MEMBRANE_FOOTPRINT_CAP_BYTES})"
            ));
        }
        Ok(())
    };

    check()?;
    std::thread::scope(|scope| {
        let local = CancellationToken::new();
        let token = local.clone();
        let (finished, signal) = mpsc::channel::<()>();
        let monitor = std::thread::Builder::new()
            .name("membrane-build-guard".into())
            .spawn_scoped(scope, move || {
                while let Err(RecvTimeoutError::Timeout) =
                    signal.recv_timeout(Duration::from_millis(100))
                {
                    if let Err(error) = check() {
                        token.cancel();
                        return Err(error);
                    }
                }
                Ok(())
            })
            .map_err(|error| format!("could not monitor resident build: {error}"))?;
        let result = service
            .start_with_cancellation(local.clone())
            .map_err(|error| format!("resident Blueprint startup service start: {error}"))
            .map(|_| service.dispatch(build, local));
        drop(finished);
        monitor
            .join()
            .map_err(|_| "resident build guard failed")??;
        check()?;
        result
    })
}

fn resident_build_request(root: &str) -> BlueprintRequest {
    let mut build = BlueprintRequest::new(
        format!("resident-build-{}", std::process::id()),
        Operation::Build,
        root,
    );
    build.deadline_ms = rightkit_repo_graph::model::MAX_BUILD_DEADLINE_MS;
    build
}

fn preserved_deferral(error: &rightkit_repo_graph::BlueprintError) -> Option<&serde_json::Value> {
    error.details.as_deref().filter(|details| {
        error.code == RESIDENT_REFRESH_DEFERRED
            && details
                .get("preservedGeneration")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    })
}

fn build_resident_repo(
    root: &Path,
    cancellation: &CancellationToken,
) -> Result<ResidentRepo, String> {
    let started = std::time::Instant::now();
    crate::lifecycle_log::emit(
        serde_json::json!({"event":"resident_blueprint_repository_build", "stage":"started", "root":root}),
    );
    move_foreign_owned_graph_sidecars_aside(root);
    let mut watcher = rightkit_repo_graph::watch::SnapshotConfig::new(root.to_path_buf())
        .snapshot_interval_ms(RESIDENT_SNAPSHOT_INTERVAL_MS)
        .healthy_snapshot_interval_ms(RESIDENT_HEALTHY_SNAPSHOT_INTERVAL_MS);
    watcher.max_bytes = RESIDENT_SNAPSHOT_MAX_BYTES;
    let service = Arc::new(NativeService::from_operation(
        rightkit_repo_graph::NativeBlueprintOperation,
        ServiceConfig::new(root.to_path_buf()).with_watcher(watcher),
    ));
    let build = resident_build_request(&root.to_string_lossy());
    let result = dispatch_resident_build(&service, build, cancellation);
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "resident_blueprint_repository_build",
        "stage": if result.as_ref().is_ok_and(|response| response.ok) { "completed" } else { "failed" },
        "root": root,
        "elapsedMs": started.elapsed().as_millis(),
    }));
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            if let Err(drain) = service.drain() {
                stderr_line!("resident Blueprint drain failed: {drain:?}");
            }
            drop(service);
            rightkit_repo_graph::memory::release_unused_memory();
            return Err(error);
        }
    };
    let generation_id = response
        .result
        .as_ref()
        .and_then(|result| result.get("generationId"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let complete = response
        .result
        .as_ref()
        .and_then(|result| result.get("complete"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    if !response.ok {
        if let Some(error) = response.error.as_ref() {
            let details = preserved_deferral(error);
            let stored_id = details
                .and_then(|value| value.get("generationId"))
                .and_then(serde_json::Value::as_str);
            if let (Some(details), Some(stored_id)) = (details, stored_id) {
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_blueprint_refresh_deferred", "root":root, "reason":error.code}),
                );
                return Ok(ResidentRepo {
                    root: root.to_string_lossy().into_owned(),
                    service,
                    generation_id: stored_id.to_owned(),
                    generation_complete: details
                        .get("complete")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true),
                    rebuild_due: false,
                });
            }
        }
    }
    if !response.ok || generation_id.is_none() {
        let detail = response
            .error
            .map(|error| {
                format!(
                    "resident Blueprint startup initial build {}: {}",
                    error.code, error.message
                )
            })
            .unwrap_or_else(|| "resident Blueprint startup initial build failed".into());
        if let Err(error) = service.drain() {
            stderr_line!("resident Blueprint drain failed: {error:?}");
        }
        drop(service);
        rightkit_repo_graph::memory::release_unused_memory();
        return Err(detail);
    }
    let Some(generation_id) = generation_id else {
        if let Err(error) = service.drain() {
            stderr_line!("resident Blueprint drain failed: {error:?}");
        }
        return Err("resident Blueprint startup initial build returned no generation".into());
    };
    Ok(ResidentRepo {
        root: root.to_string_lossy().into_owned(),
        service,
        generation_id,
        generation_complete: complete,
        rebuild_due: false,
    })
}

const RESIDENT_SUPERVISE_MIN: Duration = Duration::from_millis(250);
const RESIDENT_SUPERVISE_MAX: Duration = Duration::from_secs(1);
/// Safety net: a full registry reconcile runs at least this often.
const RESIDENT_RECONCILE_MAX: Duration = Duration::from_secs(60);

/// First wait after a watcher panic; each consecutive panic doubles it up to the cap.
const RESIDENT_PANIC_BACKOFF_MIN: Duration = Duration::from_secs(1);
const RESIDENT_PANIC_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A pass that ran this long before panicking starts a fresh backoff streak.
const RESIDENT_PANIC_STREAK_RESET: Duration = Duration::from_secs(60);

fn resident_panic_backoff(panics_in_a_row: u32) -> Duration {
    RESIDENT_PANIC_BACKOFF_MIN
        .saturating_mul(1u32 << panics_in_a_row.saturating_sub(1).min(5))
        .min(RESIDENT_PANIC_BACKOFF_MAX)
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_owned())
}

/// Records a caught watcher panic in the resident status and the lifecycle log. A panic while
/// holding the state or stage lock poisons it, and every later `lock()` would then fail and end
/// the watcher for good, so the poison is cleared here: the state is plain data and the next
/// reconcile pass rebuilds whatever the interrupted pass left half done.
fn record_resident_watcher_panic(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    stage: &Arc<Mutex<String>>,
    payload: &(dyn std::any::Any + Send),
    backoff: Duration,
) {
    let message = panic_payload_message(payload);
    let died_in = stage
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    stage.clear_poison();
    let restarts = {
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.watcher_panics = guard.watcher_panics.saturating_add(1);
        guard.last_watcher_panic = Some(format!(
            "resident Blueprint watcher panicked in stage {died_in}: {message} (restart {})",
            guard.watcher_panics
        ));
        guard.watcher_panics
    };
    state.clear_poison();
    set_supervisor_stage(stage, "panic_backoff");
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "resident_blueprint_watcher_panic",
        "stage": "failed",
        "panicStage": died_in,
        "error": message,
        "restartCount": restarts,
        "backoffMs": backoff.as_millis() as u64,
    }));
}

/// (mtime, len) of the installation registry file the reconcile reads.
/// `None` when unresolvable or absent, which always forces a reload.
fn registry_file_stat() -> Option<(std::time::SystemTime, u64)> {
    let path = crate::authorization::default_registry_path()?;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// True when a reconcile has nothing pending: initialized, no registry error,
/// no failed or oversized builds awaiting retry.
fn resident_is_settled(state: &Arc<Mutex<ResidentBlueprintState>>) -> bool {
    state.lock().is_ok_and(|state| {
        state.initialization_completed
            && state.registry_error.is_none()
            && state.build_failures.is_empty()
            && state.oversized.is_empty()
    })
}

/// Blocks up to `total`; a drain, an authority change or a file event wakes it at once.
fn sleep_until_or_shutdown(wake: &crate::wake::Wake, total: Duration) {
    wake.wait(total);
}

/// Cheap digest of everything a supervisor pass can change; equal digests
/// across passes mean the resident is idle.
fn resident_state_fingerprint(state: &Arc<Mutex<ResidentBlueprintState>>) -> String {
    let Ok(state) = state.lock() else {
        return String::new();
    };
    let mut out = format!(
        "{}|{:?}|{}|{}|{}",
        state.enrolled_repo_count,
        state.registry_error,
        state.initialization_completed,
        state.build_failures.len(),
        state.oversized.len()
    );
    for repo in &state.repos {
        out.push_str(&format!(
            "|{}:{}:{}",
            repo.root, repo.generation_id, repo.generation_complete
        ));
    }
    out
}

/// Unsettled, but with nothing to do yet: every enrolled root is either built,
/// over the snapshot limit, or failed and still inside its retry cooldown. An
/// oversized root or a persistently failing build never settles, so without this
/// the supervisor would poll at its short cadence for as long as it runs.
fn resident_is_waiting(state: &Arc<Mutex<ResidentBlueprintState>>) -> bool {
    state.lock().is_ok_and(|state| {
        let skipped = |key: &str| {
            state
                .oversized
                .get(key)
                .is_some_and(|(limit, _)| *limit == RESIDENT_SNAPSHOT_MAX_BYTES)
        };
        let now = Instant::now();
        let covered = state
            .repos
            .iter()
            .map(|repo| repo.root.as_str())
            .chain(state.build_failures.keys().map(String::as_str))
            .chain(
                state
                    .oversized
                    .keys()
                    .map(String::as_str)
                    .filter(|key| skipped(key)),
            )
            .collect::<std::collections::BTreeSet<_>>();
        state.enrolled_repo_count > 0
            && covered.len() as u64 >= state.enrolled_repo_count
            && state
                .build_failures
                .keys()
                .all(|key| skipped(key) || !retry_due(&state.build_failures, key, now))
            && state
                .repos
                .iter()
                .all(|repo| !repo.rebuild_due || state.build_failures.contains_key(&repo.root))
    })
}

fn supervise_resident_repositories(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    background_cancellation: CancellationToken,
) -> bool {
    let services = {
        let Ok(state) = state.lock() else {
            return false;
        };
        state
            .repos
            .iter()
            .map(|repo| {
                (
                    repo.root.clone(),
                    Arc::clone(&repo.service),
                    repo.rebuild_due,
                )
            })
            .collect::<Vec<_>>()
    };
    let cancellation = state
        .lock()
        .map(|state| state.cancellation.clone())
        .unwrap_or_default();
    let restart_policy = rightkit_sync::BackoffPolicy {
        base_secs: 5.0,
        max_secs: 900.0,
        pending_floor_secs: 0.0,
    };
    let mut failed = Vec::new();
    let mut recovered = Vec::new();
    for (root, service, rebuild_due) in &services {
        let restarting = service.status() != ServiceStatus::Running;
        let status = if restarting {
            let readiness = service.readiness();
            let wait = Duration::from_secs_f64(
                restart_policy.delay_secs(readiness.consecutive_failures, None),
            );
            let waiting = readiness.last_error.as_ref().is_some_and(|last| {
                let waited_ms = unix_ms_now().saturating_sub(last.at_unix_ms);
                Duration::from_millis(waited_ms) < wait
            });
            if waiting {
                continue;
            }
            if let Ok(mut state) = state.lock() {
                for repo in state.repos.iter_mut().filter(|repo| &repo.root == root) {
                    repo.rebuild_due = true;
                }
            }
            let started = service.start_with_cancellation(cancellation.clone());
            if service.readiness().restarts == readiness.restarts {
                continue;
            }
            if let Err(error) = started {
                stderr_line!("resident Blueprint restart failed: {error:?}");
            }
            service.status()
        } else {
            service.supervise_with_cancellation(cancellation.clone())
        };
        if cancellation.is_cancelled() {
            break;
        }
        if restarting
            && status != ServiceStatus::Running
            && service
                .readiness()
                .last_error
                .is_some_and(|last| last.code == RESIDENT_REFRESH_DEFERRED)
        {
            if let Err(error) = service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
            if let Ok(mut state) = state.lock() {
                state.repos.retain(|repo| &repo.root != root);
            }
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_blueprint_refresh_deferred", "root":root, "reason":RESIDENT_REFRESH_DEFERRED}),
            );
            recovered.push(root.clone());
            continue;
        }
        let detail = if status == ServiceStatus::Running {
            if !restarting {
                let due = *rebuild_due
                    && state.lock().is_ok_and(|state| {
                        !state
                            .build_failures
                            .get(root)
                            .is_some_and(|(attempts, last)| {
                                let wait = restart_policy.delay_secs(*attempts, None);
                                last.elapsed() < Duration::from_secs_f64(wait)
                            })
                    });
                if !due {
                    continue;
                }
            }
            let mut build = resident_build_request(root);
            build.input["rebuildAtMs"] = serde_json::json!(unix_ms_now());
            let built = dispatch_resident_build(service, build, &background_cancellation);
            rightkit_repo_graph::memory::release_unused_memory();
            if background_cancellation.is_cancelled() {
                break;
            }
            let error = match built {
                Ok(response) if response.ok => {
                    recovered.push(root.clone());
                    continue;
                }
                Ok(response)
                    if response
                        .error
                        .as_ref()
                        .and_then(preserved_deferral)
                        .is_some() =>
                {
                    crate::lifecycle_log::emit(
                        serde_json::json!({"event":"resident_blueprint_refresh_deferred", "root":root, "reason":RESIDENT_REFRESH_DEFERRED}),
                    );
                    recovered.push(root.clone());
                    continue;
                }
                Ok(response) => response.error.map_or_else(
                    || "build failed without detail".to_owned(),
                    |error| format!("{}: {}", error.code, error.message),
                ),
                Err(error) => error,
            };
            format!("resident Blueprint rebuild {root}: {error}")
        } else {
            let readiness = service.readiness();
            format!(
                "resident Blueprint watcher {root}: {:?}: {}",
                readiness.status,
                readiness
                    .detail
                    .as_deref()
                    .unwrap_or("watcher unavailable without detail")
            )
        };
        if detail.contains("snapshot limit exceeded") {
            if let Err(error) = service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
            skip_oversized_repository(state, root, &detail);
            continue;
        }
        crate::lifecycle_log::emit(
            serde_json::json!({"event":"resident_blueprint_supervision", "stage":"failed", "root":root, "error":detail}),
        );
        failed.push((root.clone(), detail));
    }
    if let Ok(mut state) = state.lock() {
        if let Some((_, detail)) = failed.first() {
            state.registry_error = Some(detail.clone());
        }
        for (root, detail) in &failed {
            state
                .build_failure_reasons
                .insert(root.clone(), short_failure_reason(detail));
            let entry = state
                .build_failures
                .entry(root.clone())
                .or_insert((0, Instant::now()));
            entry.0 = entry.0.saturating_add(1);
            entry.1 = Instant::now();
        }
        for root in &recovered {
            state.build_failure_reasons.remove(root);
            state.build_failures.remove(root);
        }
        if !failed.is_empty() || !recovered.is_empty() {
            save_blueprint_retry(&state);
        }
        for repo in &mut state.repos {
            if recovered.contains(&repo.root) {
                repo.rebuild_due = false;
            }
            if let Some((generation_id, complete)) = repo.service.generation_metadata() {
                repo.generation_id = generation_id;
                repo.generation_complete = complete;
            }
        }
    }
    true
}

fn skip_oversized_repository(state: &Arc<Mutex<ResidentBlueprintState>>, key: &str, error: &str) {
    let reason = format!(
        "over_snapshot_limit: {error} (limit {} bytes); skipped until the limit changes",
        RESIDENT_SNAPSHOT_MAX_BYTES
    );
    if let Ok(mut state) = state.lock() {
        state.repos.retain(|repo| repo.root != key);
        state.build_failures.remove(key);
        state.build_failure_reasons.remove(key);
        state.oversized.insert(
            key.to_owned(),
            (RESIDENT_SNAPSHOT_MAX_BYTES, reason.clone()),
        );
        save_blueprint_retry(&state);
    }
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "resident_blueprint_enrollment_skipped",
        "reason": "over_snapshot_limit",
        "root": key,
        "error": reason
    }));
}

fn reconcile_resident_repositories(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    supervisor_stage: &Arc<Mutex<String>>,
    background_cancellation: CancellationToken,
) {
    let registry = match crate::authorization::load_installation_registry() {
        Ok(registry) => registry,
        Err(error) => {
            mark_registry_error(state, error.to_string());
            return;
        }
    };
    let (roots, skipped_roots) = match enrolled_roots(&registry) {
        Ok(roots) => roots,
        Err(error) => {
            mark_registry_error(state, error);
            return;
        }
    };
    record_skipped_root_transitions(state, &skipped_roots, &roots);
    let desired = roots
        .iter()
        .map(|root| root.to_string_lossy().into_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let (existing, cancellation, failures, oversized) = {
        let Ok(mut state) = state.lock() else { return };
        state.enrolled_repo_count = desired.len() as u64;
        let mut removed = Vec::new();
        state.repos.retain(|repo| {
            let keep = desired.contains(&repo.root);
            if !keep {
                removed.push(Arc::clone(&repo.service));
            }
            keep
        });
        drop(removed);
        let tracked_before = state.build_failures.len() + state.oversized.len();
        state
            .build_failures
            .retain(|root, _| desired.contains(root));
        state
            .build_failure_reasons
            .retain(|root, _| desired.contains(root));
        state.oversized.retain(|root, _| desired.contains(root));
        if state.build_failures.len() + state.oversized.len() != tracked_before {
            save_blueprint_retry(&state);
        }
        (
            state
                .repos
                .iter()
                .map(|repo| repo.root.clone())
                .collect::<std::collections::BTreeSet<_>>(),
            background_cancellation.clone(),
            state.build_failures.clone(),
            state.oversized.clone(),
        )
    };
    let mut ordered_roots = roots;
    ordered_roots.sort_by_key(|root| failures.contains_key(&root.to_string_lossy().into_owned()));
    let mut build_errors = Vec::new();
    for root in ordered_roots {
        if cancellation.is_cancelled() {
            break;
        }
        let key = root.to_string_lossy().into_owned();
        if existing.contains(&key) {
            continue;
        }
        if oversized
            .get(&key)
            .is_some_and(|(limit, _)| *limit == RESIDENT_SNAPSHOT_MAX_BYTES)
        {
            continue;
        }
        if !retry_due(&failures, &key, Instant::now()) {
            continue;
        }
        set_supervisor_stage(supervisor_stage, &format!("build:{key}"));
        let built = build_resident_repo(&root, &cancellation);
        rightkit_repo_graph::memory::release_unused_memory();
        match built {
            Ok(repo) => {
                if cancellation.is_cancelled() {
                    if let Err(error) = repo.service.drain() {
                        stderr_line!("resident Blueprint drain failed: {error:?}");
                    }
                } else if let Ok(mut state) = state.lock() {
                    state.build_failure_reasons.remove(&key);
                    let cleared_failure = state.build_failures.remove(&key).is_some();
                    let cleared_oversized = state.oversized.remove(&key).is_some();
                    if cleared_failure || cleared_oversized {
                        save_blueprint_retry(&state);
                    }
                    if desired.contains(&repo.root)
                        && !state.repos.iter().any(|current| current.root == repo.root)
                    {
                        state.repos.push(repo);
                    }
                }
            }
            Err(error) => {
                if cancellation.is_cancelled() {
                    break;
                }
                if error.contains("snapshot limit exceeded") {
                    skip_oversized_repository(state, &key, &error);
                    continue;
                }
                if let Ok(mut state) = state.lock() {
                    state
                        .build_failure_reasons
                        .insert(key.clone(), short_failure_reason(&error));
                    let entry = state
                        .build_failures
                        .entry(key.clone())
                        .or_insert((0, Instant::now()));
                    entry.0 = entry.0.saturating_add(1);
                    entry.1 = Instant::now();
                    save_blueprint_retry(&state);
                }
                build_errors.push(error);
            }
        }
    }
    if let Ok(mut state) = state.lock() {
        if let Some(error) = build_errors.into_iter().next() {
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_blueprint_initialization", "stage":"failed", "error": error}),
            );
            state.registry_error = Some(error);
            state.initialization_completed = false;
        } else if state.repos.iter().filter(|repo| repo.watched()).count()
            + state
                .oversized
                .keys()
                .filter(|root| desired.contains(*root))
                .count()
            == desired.len()
        {
            state.registry_error = None;
            if !state.initialization_completed {
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_blueprint_initialization", "stage":"completed", "repoCount": state.repos.len()}),
                );
                state.initialization_completed = true;
            }
        }
    }
}

/// Resident Ledger maintenance cadence: the persisted document projection is
/// reconciled in the background under the same `background_authority_open`
/// gate as watcher work — never inside a retrieval request. Five minutes is
/// the maintenance interval; a faster discovery path stays available through
/// the explicit `ledger sync` operation.
const LEDGER_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(300);

const LEDGER_OWNER_RETRY_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default, Clone)]
struct LedgerPassState {
    last_attempt_ms: Option<i64>,
    last_run_ms: Option<i64>,
    last_error: Option<String>,
    last_skip: Option<String>,
    maintained: u32,
    failed: u32,
}

#[derive(Default, Clone)]
struct LedgerPasses {
    documents: LedgerPassState,
    history: LedgerPassState,
}

static LEDGER_PASSES: OnceLock<Mutex<LedgerPasses>> = OnceLock::new();

fn ledger_passes() -> &'static Mutex<LedgerPasses> {
    LEDGER_PASSES.get_or_init(|| Mutex::new(LedgerPasses::default()))
}

fn record_ledger_attempt(document: bool) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.last_attempt_ms = Some(crate::time::now_millis() as i64);
    slot.last_skip = None;
    slot.last_error = None;
}

fn record_ledger_maintained(document: bool) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.maintained = slot.maintained.saturating_add(1);
    slot.last_run_ms = Some(crate::time::now_millis() as i64);
}

fn record_ledger_failed(document: bool, error: &str) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.failed = slot.failed.saturating_add(1);
    slot.last_error = Some(error.to_owned());
}

fn record_ledger_skipped(document: bool, reason: &str) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.last_skip = Some(reason.to_owned());
}

fn ledger_pass_json(slot: &LedgerPassState) -> serde_json::Value {
    serde_json::json!({
        "lastAttemptMs": slot.last_attempt_ms,
        "lastRunMs": slot.last_run_ms,
        "lastError": slot.last_error,
        "lastSkip": slot.last_skip,
        "maintained": slot.maintained,
        "failed": slot.failed,
    })
}

fn ledger_status_json() -> serde_json::Value {
    let (owner, last_error) = crate::ledger::service::owner_status();
    let passes = {
        let guard = ledger_passes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (*guard).clone()
    };
    serde_json::json!({
        "owner": owner,
        "lastError": last_error,
        "passes": {
            "documents": ledger_pass_json(&passes.documents),
            "history": ledger_pass_json(&passes.history),
        },
    })
}

fn reconcile_resident_ledger(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    lifecycle: &LifecycleControl,
) {
    let Ok(registry) = crate::authorization::load_installation_registry() else {
        record_ledger_skipped(true, "registry_unavailable");
        return;
    };
    let owner = match crate::ledger::service::active_owner() {
        Ok(owner) => owner,
        Err(error) => {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_ledger_maintenance",
                "stage": "skipped_no_owner",
                "error": error,
            }));
            record_ledger_skipped(true, &error);
            return;
        }
    };
    record_ledger_attempt(true);
    for binding in registry.bindings() {
        let cancelled = state
            .lock()
            .map(|state| state.cancellation.is_cancelled())
            .unwrap_or(true);
        if cancelled {
            break;
        }
        let root = Path::new(&binding.root);
        let canonical_id = rightkit_context_federation::root::canonical_repository_id(root);
        let caller = match crate::ledger::service::Caller::enrolled(root, &canonical_id) {
            Ok(caller) => caller,
            Err(error) => {
                record_ledger_failed(true, &error);
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_ledger_maintenance", "stage":"skipped", "root":binding.root, "error":error}),
                );
                continue;
            }
        };
        let started = Instant::now();
        let budget = crate::ledger::limits::WorkBudget::new(
            Instant::now() + Duration::from_secs(600),
            lifecycle.background_cancellation_token(),
        );
        match owner.maintain(&caller, &budget) {
            Ok(report) => {
                record_ledger_maintained(true);
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_ledger_maintenance", "stage":"completed", "root":binding.root, "elapsedMs":started.elapsed().as_millis(), "generation":report.index_generation, "registered":report.registered, "manifestOversized":report.manifests_oversized}),
                )
            }
            Err(error) => {
                record_ledger_failed(true, &error);
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_ledger_maintenance", "stage":"failed", "root":binding.root, "elapsedMs":started.elapsed().as_millis(), "error":error}),
                )
            }
        }
    }
}

fn reconcile_resident_transcripts(lifecycle: &LifecycleControl) {
    let owner = match crate::ledger::service::active_owner() {
        Ok(owner) => owner,
        Err(error) => {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_ledger_transcripts",
                "stage": "skipped_no_owner",
                "error": error,
            }));
            record_ledger_skipped(false, &error);
            return;
        }
    };
    record_ledger_attempt(false);
    let started = Instant::now();
    let budget = crate::ledger::limits::WorkBudget::new(
        Instant::now() + Duration::from_secs(600),
        lifecycle.background_cancellation_token(),
    );
    match owner.maintain_transcripts(&budget) {
        Ok(report) if !report.enabled && report.purged_rows == 0 => record_ledger_maintained(false),
        Ok(report) => {
            record_ledger_maintained(false);
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_ledger_transcripts", "stage":"completed", "elapsedMs":started.elapsed().as_millis(), "report":report}),
            )
        }
        Err(error) => {
            record_ledger_failed(false, &error);
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_ledger_transcripts", "stage":"failed", "elapsedMs":started.elapsed().as_millis(), "error":error}),
            )
        }
    }
}

fn mark_registry_error(state: &Arc<Mutex<ResidentBlueprintState>>, error: String) {
    if let Ok(mut state) = state.lock() {
        state.repos.clear();
        state.enrolled_repo_count = 0;
        state.registry_error = Some(error);
    }
}

fn drain_resident_repositories(state: &Arc<Mutex<ResidentBlueprintState>>) {
    if let Ok(mut state) = state.lock() {
        for repo in state.repos.drain(..) {
            if let Err(error) = repo.service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
        }
    }
}

fn stop_resident_blueprint() -> Result<(), String> {
    let Some(slot) = RESIDENT_BLUEPRINT.get() else {
        return Ok(());
    };
    let mut current = slot
        .lock()
        .map_err(|_| "resident Blueprint state unavailable".to_string())?;
    if let Some(resident) = current.as_mut() {
        // Keep singleton ownership in the slot until supervisor termination is
        // observed. A timeout is surfaced to the caller; no writable worker is
        // silently detached or allowed to outlive its owner.
        resident.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT)?;
    }
    current.take();
    Ok(())
}

impl Drop for ResidentBlueprint {
    fn drop(&mut self) {
        if let Err(error) = self.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT) {
            stderr_line!("resident Blueprint stop failed: {error}");
        }
    }
}

impl ResidentBlueprint {
    fn stop_bounded(&mut self, timeout: Duration) -> Result<(), String> {
        if let Ok(state) = self.state.lock() {
            state.cancellation.cancel();
        }
        self.lifecycle.request_drain(Some("resident_runtime_exit"));
        if let Some(supervisor) = self.supervisor.as_ref() {
            if !wait_for_thread_exit(supervisor, timeout) {
                let stage = match self.state.lock() {
                    Ok(state) => supervisor_stage(&state.supervisor_stage),
                    Err(_) => "state_unavailable".to_owned(),
                };
                crate::lifecycle_log::emit(serde_json::json!({
                    "event": "resident_blueprint_supervisor_stop_timeout",
                    "stage": stage,
                    "timeoutMs": timeout.as_millis() as u64,
                }));
                return Err(format!(
                    "resident Blueprint supervisor drain timeout; singleton retained (supervisor stage at timeout: {stage})"
                ));
            }
        }
        if let Some(supervisor) = self.supervisor.take() {
            supervisor
                .join()
                .map_err(|_| "resident Blueprint supervisor panicked while draining".to_string())?;
        }
        if let Some(ledger) = self.ledger_supervisor.as_ref() {
            if !wait_for_thread_exit(ledger, timeout) {
                crate::lifecycle_log::emit(serde_json::json!({
                    "event": "resident_ledger_maintenance_stop_timeout",
                    "timeoutMs": timeout.as_millis() as u64,
                }));
                return Err(
                    "resident Ledger maintenance drain timeout; singleton retained".to_owned(),
                );
            }
        }
        if let Some(ledger) = self.ledger_supervisor.take() {
            ledger
                .join()
                .map_err(|_| "resident Ledger maintenance panicked while draining".to_string())?;
        }
        drain_resident_repositories(&self.state);
        Ok(())
    }
}

fn wait_for_thread_exit(thread: &std::thread::JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !thread.is_finished() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        rightkit_wait::named("resident thread exit").settle(Duration::from_millis(5));
    }
    true
}

pub(crate) fn resident_blueprint_service(repo_root: &Path) -> Option<Arc<NativeService>> {
    let slot = RESIDENT_BLUEPRINT.get()?;
    let current = slot.lock().ok()?;
    let resident = current.as_ref()?;
    let state = resident.state.lock().ok()?;
    let wanted = std::fs::canonicalize(repo_root)
        .map(|path| path.to_string_lossy().to_lowercase())
        .unwrap_or_else(|_| repo_root.to_string_lossy().to_lowercase());
    state
        .repos
        .iter()
        .find(|repo| {
            if repo
                .root
                .eq_ignore_ascii_case(repo_root.to_string_lossy().as_ref())
            {
                return true;
            }
            std::fs::canonicalize(&repo.root)
                .map(|path| path.to_string_lossy().to_lowercase() == wanted)
                .unwrap_or(false)
        })
        .filter(|repo| repo.watched())
        .map(|repo| Arc::clone(&repo.service))
}

/// Actual resident watcher state for health and Hub composition.
pub fn resident_blueprint_status() -> serde_json::Value {
    let Some(slot) = RESIDENT_BLUEPRINT.get() else {
        return serde_json::json!({
            "watcherRunning": false,
            "enrolledRepoCount": 0,
            "watcherIdentity": null,
        });
    };
    let Ok(current) = slot.lock() else {
        return serde_json::json!({"watcherRunning": false, "enrolledRepoCount": 0});
    };
    let Some(resident) = current.as_ref() else {
        return serde_json::json!({
            "watcherRunning": false,
            "enrolledRepoCount": 0,
            "watcherIdentity": null,
        });
    };
    let Ok(state) = resident.state.lock() else {
        return serde_json::json!({"watcherRunning": false, "enrolledRepoCount": 0});
    };
    resident_status_json(&state)
}

fn resident_status_json(state: &ResidentBlueprintState) -> serde_json::Value {
    let skipped = state.oversized.len();
    let required = (state.enrolled_repo_count as usize).saturating_sub(skipped);
    let watcher_running = required > 0
        && state.repos.len() == required
        && state
            .repos
            .iter()
            .all(|repo| repo.service.status() == ServiceStatus::Running);
    let watcher_ready = watcher_running && state.repos.iter().all(ResidentRepo::watched);
    let running = state.repos.iter().filter(|repo| repo.watched()).count();
    let coverage =
        if watcher_ready && skipped == 0 && state.repos.iter().all(|repo| repo.generation_complete)
        {
            "complete"
        } else {
            "partial"
        };
    let identities = state
        .repos
        .iter()
        .map(|repo| {
            let events = repo.service.events();
            let readiness = repo.service.readiness();
            serde_json::json!({
                "root": repo.root,
                "state": readiness.status.as_str(),
                "ready": repo.watched(),
                "stale": !repo.watched(),
                "detail": readiness.detail,
                "restarts": readiness.restarts,
                "consecutiveFailures": readiness.consecutive_failures,
                "lastError": readiness.last_error,
                "generationId": repo.generation_id,
                "complete": repo.generation_complete,
                "eventSequence": events.last().map(|event| event.sequence).unwrap_or(0),
                "lastEvent": events.last().map(|event| event.kind.clone()),
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "watcherRunning": watcher_running,
        "watcherReady": watcher_ready,
        "watcherState": if watcher_ready { "running" } else if state.enrolled_repo_count == 0 { "not_configured" } else if !state.repos.is_empty() { "degraded" } else { "watcher_unavailable" },
        "watcherCoverage": coverage,
        "stale": state.enrolled_repo_count > 0 && !watcher_ready,
        "watcherRestarts": state.watcher_panics,
        "watcherLastPanic": state.last_watcher_panic,
        "watcherDetail": state.registry_error.clone().or_else(|| state.last_watcher_panic.clone().filter(|_| !watcher_ready)).or_else(|| (skipped > 0 || !state.build_failures.is_empty()).then(|| format!("{} of {} enrolled roots watched; {} over the snapshot limit, {} failing to build or watch", running, state.enrolled_repo_count, skipped, state.build_failures.len()))).or_else(|| (coverage == "partial").then_some("generation_partial_coverage".into())),
        "skippedRepositories": state.oversized.iter().map(|(root, (limit, reason))| serde_json::json!({"root": root, "limit": limit, "reason": reason})).collect::<Vec<_>>(),
        "enrolledRepoCount": state.enrolled_repo_count,
        "missingRoots": state.skipped_roots.iter().filter(|(_, reason)| reason.as_str() == "missing").map(|(root, _)| root.clone()).collect::<Vec<_>>(),
        "watcherIdentity": identities,
        "buildFailures": state.build_failures.iter().map(|(root, (count, last))| serde_json::json!({"root": root, "consecutiveFailures": count, "lastAttemptAgeSecs": last.elapsed().as_secs(), "nextRetryInSecs": retry_cooldown(*count).saturating_sub(last.elapsed()).as_secs(), "lastError": state.build_failure_reasons.get(root)})).collect::<Vec<_>>(),
        "coverageReport": coverage_report_json(state),
    })
}

pub fn install_lifecycle_control(control: LifecycleControl) -> Result<(), String> {
    let slot = LIFECYCLE_CONTROL.get_or_init(|| RwLock::new(LifecycleControl::default()));
    *slot
        .write()
        .map_err(|_| "lifecycle control unavailable".to_string())? = control;
    Ok(())
}

pub fn lifecycle_control() -> LifecycleControl {
    LIFECYCLE_CONTROL
        .get_or_init(|| RwLock::new(LifecycleControl::default()))
        .read()
        .map(|control| control.clone())
        .unwrap_or_default()
}

struct ResidentEngineClaim;

impl ResidentEngineClaim {
    fn acquire() -> Result<Self, String> {
        RESIDENT_ENGINE_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| "membrane_resident_already_active".to_string())
    }
}

impl Drop for ResidentEngineClaim {
    fn drop(&mut self) {
        RESIDENT_ENGINE_ACTIVE.store(false, Ordering::Release);
    }
}

/// OS-backed owner for the installed resident engine, held through `rightkit-fs`.  The lock is
/// acquired before any store, embedder, watcher, or listener initialization.  A contender fails
/// closed instead of selecting another port/store.  The OS drops the lock if the process dies;
/// the owner record (pid, host, label) lives in the sibling `membrane-engine.lock.owner`.
pub(crate) struct EngineOwner {
    _lock: rightkit_fs::lock::FileLock,
}

impl EngineOwner {
    pub(crate) fn acquire(runtime: &Runtime) -> Result<Self, String> {
        Self::acquire_waiting(runtime, Duration::ZERO)
    }

    /// Like `acquire`, but a busy lock is retried for up to `wait` before failing closed.
    pub(crate) fn acquire_waiting(runtime: &Runtime, wait: Duration) -> Result<Self, String> {
        std::fs::create_dir_all(&runtime.workspace_root)
            .map_err(|error| format!("create resident state root: {error}"))?;
        let state_root = std::fs::canonicalize(&runtime.workspace_root)
            .map_err(|error| format!("canonicalize resident state root: {error}"))?;
        let path = state_root.join("tools/.cache/memory/membrane-engine.lock");
        let parent = path
            .parent()
            .ok_or_else(|| "resident owner lock has no parent".to_string())?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create resident owner lock directory: {error}"))?;
        let options = rightkit_fs::lock::LockOptions::wait(wait).labeled("membrane-engine");
        let lock =
            rightkit_fs::lock::FileLock::acquire(&path, &options).map_err(|error| match error {
                rightkit_fs::FsError::Locked { .. } | rightkit_fs::FsError::LockTimeout { .. } => {
                    emit_lifecycle("owner_contended", Some("owner_lock_held"));
                    format!("membrane_engine_already_owned: {error}")
                }
                other => format!("open resident owner lock {}: {other}", path.display()),
            })?;
        emit_lifecycle("owner_acquired", Some("resident_engine"));
        Ok(Self { _lock: lock })
    }
}

impl Drop for EngineOwner {
    fn drop(&mut self) {
        emit_lifecycle("owner_released", Some("resident_engine"));
    }
}

fn coverage_report_json(state: &ResidentBlueprintState) -> serde_json::Value {
    let watched = state.repos.iter().filter(|repo| repo.watched()).count();
    let bound = state.enrolled_repo_count as usize + state.skipped_roots.len();
    let mut unwatched = state
        .skipped_roots
        .iter()
        .map(|(root, reason)| serde_json::json!({"root": root, "reason": reason}))
        .collect::<Vec<_>>();
    for (root, (limit, reason)) in &state.oversized {
        unwatched.push(serde_json::json!({"root": root, "reason": format!("over_snapshot_limit: {reason} (limit {limit} bytes)")}));
    }
    for (root, (count, _)) in &state.build_failures {
        if !state
            .repos
            .iter()
            .any(|repo| &repo.root == root && repo.watched())
        {
            let why = state
                .build_failure_reasons
                .get(root)
                .map(|error| format!(": {error}"))
                .unwrap_or_default();
            unwatched.push(serde_json::json!({"root": root, "reason": format!("build_failed: {count} consecutive failures{why}")}));
        }
    }
    let roots: Vec<serde_json::Value> = state
        .repos
        .iter()
        .map(|repo| {
            crate::blueprint_wire::root_entry(
                &repo.root,
                Some(&serde_json::Value::String(repo.generation_id.clone())),
                Some(repo.generation_complete),
                repo.service.readiness().status.as_str(),
            )
        })
        .collect();
    serde_json::json!({
        "boundRoots": bound,
        "watchedRoots": watched,
        "summary": format!("{watched} of {bound} enrolled roots watched"),
        "unwatched": unwatched,
        "roots": roots,
    })
}

fn build_info() -> serde_json::Value {
    serde_json::json!({
        "product_version": crate::paths::HOST_BUILD,
        "membrane_source_commit": crate::release_identity::source_commit().unwrap_or("unknown"),
        "source_tree_sha256": crate::release_identity::source_tree_sha256().unwrap_or("unknown"),
        "release_generation": crate::release_identity::release_generation(),

        "release_identity_source": crate::release_identity::source_kind(),
        "store_replacement": rightkit_memory_store::store_replacement_status(&crate::cli::cortex_db_path()),
        "store_schema": rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION,
        "target": crate::release_identity::target_triple(),
    })
}

pub(crate) fn prepare_runtime_identity(
    runtime: &Runtime,
) -> Result<
    (
        crate::installation_identity::InstallationIdentity,
        crate::installation_identity::StartupClaim,
    ),
    String,
> {
    crate::installation_identity::prepare_service_start(&runtime.workspace_root)
        .map_err(|error| format!("prepare installation identity: {error}"))
}

static RESIDENT_STORE: RwLock<Option<crate::MemoryStore>> = RwLock::new(None);

pub(crate) fn install_resident_store(store: crate::MemoryStore) -> Result<(), String> {
    let mut held = RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if held.is_some() {
        return Err("resident Cortex store already owned".to_owned());
    }
    *held = Some(store);
    Ok(())
}

pub(crate) fn replace_resident_store(store: crate::MemoryStore) {
    *RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store);
}

pub(crate) fn release_resident_store(
    unloaded: &crate::MemoryStore,
    busy: impl FnOnce() -> bool,
) -> bool {
    let mut held = RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if busy() {
        return false;
    }
    *held = Some(unloaded.clone());
    true
}

pub(crate) fn resident_store() -> Option<crate::MemoryStore> {
    RESIDENT_STORE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub(crate) fn resident_store_for_db(path: &Path) -> Option<crate::MemoryStore> {
    let store = resident_store()?;
    let exe = std::env::current_exe().ok()?;
    let runtime = runtime_from_installed_exe(&exe).ok()?;
    let requested = std::fs::canonicalize(path).ok()?;
    let installed = std::fs::canonicalize(runtime.db).ok()?;
    if requested == installed {
        Some(store)
    } else {
        None
    }
}

pub(crate) fn open_installed_store() -> Result<crate::MemoryStore, String> {
    if let Some(store) = resident_store() {
        return Ok(store);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    if let Some(parent) = runtime.db.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::MemoryStore::try_open(
        crate::MemDb::open(&runtime.db).map_err(|error| error.to_string())?,
    )
}

pub(crate) fn emit_lifecycle(event: &str, reason: Option<&str>) {
    let mut value = serde_json::json!({
        "event": event,
        "pid": std::process::id(),
        "observedAtUnixMs": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or_default(),
    });
    if let Some(reason) = reason {
        value["reason"] = serde_json::Value::String(reason.to_owned());
    }
    crate::lifecycle_log::emit(value);
}

/// Foreground hook owner. Opens persisted Cortex rows without loading the
/// optional embedding runtime; callers use its lexical read-only arm.
pub(crate) fn open_installed_lexical_store() -> Result<crate::MemoryStore, String> {
    if let Some(store) = resident_store() {
        return Ok(store);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    // Hook startup is a read-only bounded path.  In particular, do not create
    // an absent store here: missing sealed state must become a typed omission.
    crate::MemoryStore::try_open_lexical(
        crate::MemDb::open_read_only(&runtime.db).map_err(|error| error.to_string())?,
    )
}

/// The resident's paths: its state root, the Cortex database inside it, and where the binary
/// was found (`Helpers/` in an installed the host app).
pub(crate) struct Runtime {
    pub(crate) workspace_root: PathBuf,
    pub(crate) db: PathBuf,
    pub(crate) stable_current: Option<PathBuf>,
    pub(crate) version_root: Option<PathBuf>,
}

pub(crate) fn shared_runtime_root() -> Option<PathBuf> {
    let kind = crate::paths::SHARED_RUNTIME_DIR.filter(|kind| !kind.is_empty())?;
    let state = crate::paths::state_root();
    let vendor = state.parent()?.parent()?;
    Some(vendor.join("shared").join("tools").join(kind))
}

#[cfg(unix)]
fn not_writable_by_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o022 == 0)
}

#[cfg(not(unix))]
fn not_writable_by_others(_path: &Path) -> bool {
    true
}

fn shared_runtime_version_dir(exe: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(shared_runtime_root()?).ok()?;
    let real = std::fs::canonicalize(exe).ok()?;
    let version_dir = real.parent()?;
    let named = version_dir.file_name().is_some_and(|name| !name.is_empty());
    if named
        && version_dir.parent() == Some(root.as_path())
        && not_writable_by_others(version_dir)
        && not_writable_by_others(&real)
    {
        Some(version_dir.to_path_buf())
    } else {
        None
    }
}

/// The host app's layout (C1): the binary sits in `Helpers/` (`Contents/Helpers` on the Mac), beside
/// the engine binary in a Linux install, or in a shared runtime copy, and state lives in the shared
/// state root (`paths::state_root`). A binary anywhere else is a development build and resolves only
/// when `RIGHTKIT_CONTEXT_STATE_ROOT` names the state it may touch.
pub(crate) fn runtime_from_installed_exe(exe: &Path) -> Result<Runtime, String> {
    let helpers = exe
        .parent()
        .ok_or_else(|| "executable has no parent".to_string())?;
    let in_helpers = helpers.file_name().is_some_and(|name| name == "Helpers");
    let in_linux_install = cfg!(target_os = "linux")
        && crate::paths::ENGINE_BINARY
            .filter(|name| !name.is_empty())
            .is_some_and(|name| helpers.join(name).is_file());
    let shared = if in_helpers || in_linux_install {
        None
    } else {
        shared_runtime_version_dir(exe)
    };
    let pinned = crate::qa_env::state_root().is_some_and(|value| !value.is_empty());
    if !in_helpers && !in_linux_install && shared.is_none() && !pinned {
        return Err(if cfg!(target_os = "linux") {
            concat!(
                "executable is not in a ",
                env!("RIGHTKIT_CONTEXT_HOST_TITLE"),
                " install: not under Helpers, no engine binary beside it and not a shared runtime copy"
            )
            .into()
        } else {
            concat!(
                "executable is not under ",
                env!("RIGHTKIT_CONTEXT_HOST_TITLE"),
                " Helpers and is not a shared runtime copy"
            )
            .into()
        });
    }
    let helpers = shared.as_deref().unwrap_or(helpers);
    let state = crate::paths::state_root();
    Ok(Runtime {
        db: crate::cli::cortex_db_path(),
        workspace_root: state,
        stable_current: Some(helpers.to_path_buf()),
        version_root: Some(helpers.to_path_buf()),
    })
}

/// Projection used only by explicit native enrollment (`membrane init`, non-dry-run). It derives
/// paths from the installed executable's the host app layout; it never falls back to workspace or
/// process CWD state. The installation identity is loaded through its canonical owner: an absent
/// identity is created once (exclusive, never replacing), an existing one is returned byte for
/// byte, and a malformed one fails. It claims no startup, mints no service instance id and
/// advances no generation.
pub fn installed_binding_projection() -> Result<serde_json::Value, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    let paths =
        crate::installation_identity::InstallationPaths::for_workspace(&runtime.workspace_root);
    let identity = crate::installation_identity::load_or_create_installation(&paths.identity)
        .map_err(|e| format!("load installed identity {}: {e}", paths.identity.display()))?;
    Ok(serde_json::json!({
        "workspaceRoot": runtime.workspace_root,
        "stableCurrent": runtime.stable_current,
        "db": runtime.db,
        "installationId": identity.installation_id,
        "createdAt": identity.created_at,
        "startupGeneration": identity.startup_generation,
        "serviceInstanceId": identity.current_service_instance_id,
    }))
}

// Installed ownership lasts until OS process exit, including any blocking
// tasks left behind by Tokio shutdown_timeout. Never unlock beneath a writer.
static INSTALLED_ENGINE_OWNER: OnceLock<EngineOwner> = OnceLock::new();
static RESIDENT_SERVICE_ID: OnceLock<String> = OnceLock::new();

pub(crate) fn resident_service_id() -> Option<&'static str> {
    RESIDENT_SERVICE_ID.get().map(String::as_str)
}

/// What `membrane serve` holds for the life of the resident: the identity claim, the
/// environment the engine reads, the Blueprint supervisor, and the lifecycle control that
/// drains them. The owner lock lives in a process-wide static and is released at process exit.
pub struct ResidentEngine {
    pub db: PathBuf,
    pub state_root: PathBuf,
    pub started: Instant,
    pub identity: crate::installation_identity::InstallationIdentity,
    pub claim: crate::installation_identity::StartupClaim,
    lifecycle: LifecycleControl,
    _claim: ResidentEngineClaim,
}

impl ResidentEngine {
    pub fn lifecycle(&self) -> LifecycleControl {
        self.lifecycle.clone()
    }

    /// Drain background work and stop the Blueprint supervisor. The owner lock is released at
    /// process exit.
    pub fn stop(&self, reason: &str) -> Result<(), String> {
        self.lifecycle.request_drain(Some(reason));
        stop_resident_blueprint()?;
        emit_lifecycle("engine_stopped", Some("resident_engine"));
        Ok(())
    }
}

/// Start the sole resident engine; `serve` calls this once. The owner lock is the first
/// stateful operation: store opening, identity minting, watchers and the endpoint all come after
/// exclusive ownership. A contender fails with `membrane_engine_already_owned: ...` and must
/// exit 0 ("already serving"). Background work is authorized here for the whole life of the
/// resident; there are no holders to grant or drain it.
pub fn start_resident_engine(lifecycle: LifecycleControl) -> Result<ResidentEngine, String> {
    crate::paths::install_blueprint_state_root();
    let startup_started = Instant::now();
    emit_lifecycle("activation_requested", Some("resident_engine"));
    let claim = ResidentEngineClaim::acquire()?;
    install_lifecycle_control(lifecycle.clone())?;
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    let emit_startup_stage = |stage: &str, stage_started: Instant| {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "membrane_startup_stage",
            "stage": stage,
            "durationMs": stage_started.elapsed().as_millis() as u64,
            "elapsedMs": startup_started.elapsed().as_millis() as u64,
        }));
    };
    let stage_started = Instant::now();
    let owner = EngineOwner::acquire(&runtime)?;
    emit_startup_stage("ownership", stage_started);
    INSTALLED_ENGINE_OWNER
        .set(owner)
        .map_err(|_| "installed engine already initialized".to_owned())?;
    let stage_started = Instant::now();
    // Debug builds publish the resolved bindings through the environment for the debug-only
    // overrides that read them back; a release build reads no such variable, so it sets none.
    crate::paths::set_resident_workspace(runtime.workspace_root.clone());
    crate::catalog::default_catalog_path().map_err(|error| error.to_string())?;
    emit_startup_stage("environment", stage_started);
    // State the retrieval mode once at startup: with no model, recall is lexical and
    // graph-only, and the resident log is where that is visible before any command is run.
    stderr_line!(
        "[startup] {}",
        crate::resident_model::status().readiness.line()
    );
    let stage_started = Instant::now();
    let (identity, startup_claim) = prepare_runtime_identity(&runtime)?;
    emit_startup_stage("identity", stage_started);
    // Publish the handshake manifest before the endpoint admits any peer; a
    // resident that has not published it must refuse every handshake.
    let active_manifest = crate::installation_manifest::build_active_manifest(
        &identity,
        &startup_claim,
        &runtime.workspace_root,
    );
    let stage_started = Instant::now();
    crate::installation_manifest::publish_active_manifest(active_manifest)
        .map_err(|error| format!("publish installation manifest: {error}"))?;
    emit_startup_stage("active_manifest", stage_started);
    std::env::set_var(
        "RIGHTKIT_CONTEXT_INSTALLATION_ID",
        &identity.installation_id,
    );
    std::env::set_var(
        crate::paths::host_env_name("SERVICE_INSTANCE_ID"),
        &startup_claim.service_instance_id,
    );
    RESIDENT_SERVICE_ID
        .set(startup_claim.service_instance_id.clone())
        .map_err(|_| "resident service identity already initialized".to_owned())?;
    // Start only after all pre-serve initialization can still fail, so a
    // startup error leaves no detached watcher behind.
    lifecycle.grant_background("resident_serve");
    let stage_started = Instant::now();
    start_resident_blueprint()?;
    emit_startup_stage("blueprint_supervisor_dispatch", stage_started);
    Ok(ResidentEngine {
        db: runtime.db.clone(),
        state_root: runtime.workspace_root.clone(),
        started: startup_started,
        identity,
        claim: startup_claim,
        lifecycle,
        _claim: claim,
    })
}

// ---------------------------------------------------------------------------
// Resident endpoint (C3)
// ---------------------------------------------------------------------------

use rightkit_context_protocol::{
    RESIDENT_APP as ENDPOINT_APP, RESIDENT_SERVICE as ENDPOINT_SERVICE,
};
const ENDPOINT_RANK: u8 = 10;

/// A running endpoint. Dropping it releases the socket or pipe and removes
/// the discovery record.
pub struct Endpoint {
    hosted: rightkit_daemon::Hosted,
}

impl Endpoint {
    /// Socket path (Mac) or pipe name (Windows) the endpoint is bound to,
    /// for `resident.json`.
    pub fn endpoint(&self) -> String {
        self.hosted.record().endpoint.clone()
    }

    pub fn shutdown(&self) {
        self.hosted.shutdown();
    }

    /// Block until the endpoint released, or the timeout passes.
    pub fn wait_released(&self, timeout: Duration) -> bool {
        self.hosted.wait_released(timeout)
    }
}

struct EndpointHandler;

impl rightkit_daemon::Handler for EndpointHandler {
    fn call(
        &self,
        _cx: &rightkit_daemon::CallContext,
        method: &str,
        params: &serde_json::Value,
        _emit: &rightkit_daemon::Emit,
    ) -> Result<serde_json::Value, rightkit_daemon::ServiceError> {
        let answer = self.answer(method, params);
        serde_json::to_value(answer).map_err(|error| {
            rightkit_daemon::ServiceError::new("internal_error", error.to_string())
        })
    }
}

impl EndpointHandler {
    fn answer(
        &self,
        method: &str,
        params: &serde_json::Value,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::{ResidentAnswerV1, ResidentOp, ResidentRequestV1};
        let request: ResidentRequestV1 = match serde_json::from_value(params.clone()) {
            Ok(request) => request,
            Err(error) => {
                return ResidentAnswerV1::failure("bad_request", error.to_string(), false);
            }
        };
        if request.v != rightkit_context_protocol::RESIDENT_ENDPOINT_VERSION {
            return ResidentAnswerV1::failure(
                "version_unsupported",
                "unsupported request version",
                false,
            );
        }
        if request.op.as_str() != method {
            return ResidentAnswerV1::failure("bad_request", "op does not match method", false);
        }
        if !lifecycle_control().admission_open() {
            return ResidentAnswerV1::failure("draining", "resident is shutting down", true);
        }
        if request.op == ResidentOp::Embed {
            return Self::embed(request.args);
        }
        let Some(store) = resident_store() else {
            return ResidentAnswerV1::failure("starting", "the memory store is not open yet", true);
        };
        let args = request.args;
        match request.op {
            ResidentOp::Pull => Self::fold_pull_answer(crate::cli::op_pull(&args)),
            ResidentOp::Blueprint => Self::blueprint(&args),
            ResidentOp::Push => Self::push(&store, &args),
            ResidentOp::Status => ResidentAnswerV1::success(Self::status(&store)),
            ResidentOp::Hook => ResidentAnswerV1::success(crate::hook::run_hook_payload(args)),
            ResidentOp::MemorySearch => Self::fold(crate::cli::op_memory_search(&store, &args)),
            ResidentOp::MemoryDelete => Self::fold(crate::cli::op_memory_delete(&store, &args)),
            ResidentOp::AdaptOperator => Self::status_envelope(
                crate::adapt_service::operator_response(&store, &args.to_string()),
            ),
            ResidentOp::AdaptObservation => Self::status_envelope(
                crate::serve::observation_body_response(&store, &args.to_string()),
            ),
            ResidentOp::TranscriptTip => {
                Self::status_envelope(crate::adapt_observations::session_transcript::tip_response(
                    &store,
                    &args.to_string(),
                ))
            }
            ResidentOp::Embed => Self::embed(args),
        }
    }

    fn embed(args: serde_json::Value) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::{
            EmbedArgs, EmbedDataV1, EmbedRole, ResidentAnswerV1, EMBED_MAX_TEXTS,
            EMBED_MAX_TEXT_BYTES,
        };
        let args: EmbedArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(error) => {
                return ResidentAnswerV1::failure("bad_request", error.to_string(), false);
            }
        };
        if args.texts.is_empty()
            || args.texts.len() > EMBED_MAX_TEXTS
            || args
                .texts
                .iter()
                .any(|text| text.is_empty() || text.len() > EMBED_MAX_TEXT_BYTES)
        {
            return ResidentAnswerV1::failure(
                "bad_request",
                "embed takes 1 to 32 texts of 1 to 8192 bytes",
                false,
            );
        }
        let query = args.role == EmbedRole::Query;
        match crate::resident_model::embed_for_client(&args.texts, query, args.load) {
            Ok((pipeline, vectors)) => {
                match serde_json::to_value(EmbedDataV1 { pipeline, vectors }) {
                    Ok(data) => ResidentAnswerV1::success(data),
                    Err(error) => {
                        ResidentAnswerV1::failure("operation_failed", error.to_string(), false)
                    }
                }
            }
            Err((code, message, retryable)) => ResidentAnswerV1::failure(code, message, retryable),
        }
    }

    fn status_envelope(answer: (u16, String)) -> rightkit_context_protocol::ResidentAnswerV1 {
        let (status, text) = answer;
        let body = match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => value,
            Err(_) => serde_json::Value::String(text),
        };
        rightkit_context_protocol::ResidentAnswerV1::success(
            serde_json::json!({"status": status, "body": body}),
        )
    }

    fn blueprint(args: &serde_json::Value) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::ResidentAnswerV1;
        // Every path this op takes, by its text, before anything below looks at one.
        let text = |name: &str| args.get(name).and_then(serde_json::Value::as_str);
        let query = |index: usize| {
            args.get("query")
                .and_then(|query| query.get(index))
                .and_then(serde_json::Value::as_str)
        };
        let checked_file = query(1).filter(|_| query(0) == Some("check"));
        if [text("cwd"), text("file"), checked_file]
            .into_iter()
            .flatten()
            .any(|path| !crate::outside_path::accepted(path))
        {
            return ResidentAnswerV1::failure("bad_request", crate::outside_path::REFUSED, false);
        }
        crate::blueprint_wire::note_change(args);
        if let Some(checked) = crate::sensor_hub::resident_check(args) {
            return Self::fold(checked);
        }
        let writes = args
            .get("query")
            .and_then(serde_json::Value::as_array)
            .and_then(|query| query.first())
            .and_then(serde_json::Value::as_str)
            .is_some_and(|verb| verb == "build" || verb == "refresh");
        let size_check = args.get("sizeCheck").and_then(serde_json::Value::as_bool) == Some(true);
        if writes && size_check {
            if let Some(cwd) = args.get("cwd").and_then(serde_json::Value::as_str) {
                let mut config = rightkit_repo_graph::watch::SnapshotConfig::new(cwd);
                config.max_bytes = RESIDENT_SNAPSHOT_MAX_BYTES;
                match rightkit_repo_graph::watch::check_limits(
                    &config,
                    &rightkit_repo_graph::CancellationToken::new(),
                ) {
                    Ok(()) => {}
                    Err(rightkit_repo_graph::watch::SnapshotError::Limit {
                        kind,
                        actual,
                        limit,
                    }) => {
                        return ResidentAnswerV1::failure(
                            "over_snapshot_limit",
                            format!(
                                "over_snapshot_limit: {kind} (actual {actual}, limit {limit}); not built"
                            ),
                            false,
                        );
                    }
                    Err(error) => {
                        return ResidentAnswerV1::failure(
                            "operation_failed",
                            error.to_string(),
                            false,
                        );
                    }
                }
            }
        }
        let answer = crate::sensor_hub::observe_blueprint(args, crate::cli::op_blueprint(args));
        let wants_identity =
            args.get("servedBy").and_then(serde_json::Value::as_bool) == Some(true);
        Self::fold(answer.map(|mut data| {
            if wants_identity {
                if let serde_json::Value::Object(fields) = &mut data {
                    fields.insert(
                        "servedBy".into(),
                        crate::release_identity::engine_identity("resident"),
                    );
                }
            }
            data
        }))
    }

    fn fold(
        result: Result<serde_json::Value, String>,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::ResidentAnswerV1;
        match result {
            Ok(data) => ResidentAnswerV1::success(data),
            Err(error) => ResidentAnswerV1::failure("operation_failed", error, false),
        }
    }

    fn fold_pull_answer(
        result: Result<serde_json::Value, String>,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        match result {
            Err(error) if error.starts_with(crate::authorization::PULL_REFUSAL_PREFIX) => {
                rightkit_context_protocol::ResidentAnswerV1::failure(
                    crate::authorization::PULL_REFUSAL_CODE,
                    error,
                    false,
                )
            }
            other => Self::fold(other),
        }
    }

    fn push(
        store: &crate::MemoryStore,
        args: &serde_json::Value,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::ResidentAnswerV1;
        let Some(request) = args.as_object() else {
            return ResidentAnswerV1::failure("bad_request", "push args must be an object", false);
        };
        let (status, body) = crate::serve::explicit_memory_response(
            store,
            rightkit_context_protocol::explicit::ExplicitOperation::Remember,
            request,
        );
        if (200..300).contains(&status) {
            ResidentAnswerV1::success(body)
        } else {
            let text = |key: &str| {
                body.get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            ResidentAnswerV1::failure(
                &text("code").unwrap_or_else(|| format!("http_{status}")),
                text("error").unwrap_or_else(|| "memory write refused".into()),
                status >= 500,
            )
        }
    }

    fn status(store: &crate::MemoryStore) -> serde_json::Value {
        serde_json::json!({
            "running": true,
            "pid": std::process::id(),
            "build": build_info(),
            "blueprint": resident_blueprint_status(),
            "ledger": ledger_status_json(),
            "embedderDim": store.embedder_dim(),
            "model": crate::resident_model::status().to_json(),
            "background": lifecycle_control().background_authority_open(),
        })
    }
}

pub fn start_endpoint(state_root: &Path) -> Result<Endpoint, String> {
    let suite = rightkit_daemon::Suite::at(state_root)
        .map_err(|error| format!("resident endpoint root: {error}"))?;
    let allowlist = rightkit_daemon::Allowlist::new().allow(
        ENDPOINT_APP,
        rightkit_context_protocol::ResidentOp::ALL
            .map(rightkit_context_protocol::ResidentOp::as_str),
    );
    let config = rightkit_daemon::ServiceConfig::new(
        ENDPOINT_SERVICE,
        "membrane-resident",
        ENDPOINT_RANK,
        crate::paths::HOST_BUILD,
        allowlist,
    );
    let hosted = rightkit_daemon::host(&suite, config, Arc::new(EndpointHandler))
        .map_err(|error| format!("start resident endpoint: {error}"))?;
    emit_lifecycle("ready", Some("endpoint"));
    Ok(Endpoint { hosted })
}

#[cfg(test)]
mod embed_endpoint_tests {
    use super::*;
    use rightkit_context_protocol::{ResidentOp, ResidentRequestV1, EMBED_MAX_TEXTS};

    fn code(args: serde_json::Value) -> String {
        let request = ResidentRequestV1::new(ResidentOp::Embed, args);
        let params = serde_json::to_value(request).unwrap();
        let answer = EndpointHandler.answer("embed", &params);
        assert!(!answer.ok);
        answer.error.unwrap().code
    }

    #[test]
    fn out_of_bounds_is_refused_and_no_model_answers_without_waiting() {
        let many = vec!["a"; EMBED_MAX_TEXTS + 1];
        let long = "a".repeat(9000);
        for texts in [
            serde_json::json!([]),
            serde_json::json!(many),
            serde_json::json!([long]),
        ] {
            assert_eq!(
                code(serde_json::json!({"role": "query", "texts": texts})),
                "bad_request"
            );
        }
        let answered = code(serde_json::json!({"role": "query", "texts": ["tax"]}));
        assert!(answered.starts_with("embed_"), "{answered}");
    }
}
