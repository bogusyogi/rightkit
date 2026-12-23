use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Once, OnceLock, Weak};
use std::time::{Duration, Instant};

use rightkit_system_monitor::process_window::{self as procstats, Window};
use serde_json::json;

use super::{
    healthy_since, now_secs, settle, DiskIndexStatus, Found, Health, Host, IndexedSize, Level,
    VolumeStatus, INDEX_BACKOFF_FOLDERS, INDEX_ENTRIES, INDEX_HEAP,
};
use crate::backend::{self, Backend, EntryData, Excludes, Listing, WatchMsg, Watcher};
use crate::policy::{self, TripLadder as Ladder, DEFAULT_EXCLUDES};
use crate::watchdog::{running_state, CounterWindow, RescanWindow, Signal};
use crate::{
    ChangeBatch, Config, EntryKind, Index, RescanGate, SearchOptions, Status, StopCheck,
    WriteBudgetConfig,
};

const HEALTH_TICK: Duration = Duration::from_secs(60);
const RESCAN_LIMIT: u32 = 2;
const RESCAN_WINDOW: Duration = Duration::from_secs(15 * 60);
const CRAWL_LIMIT: Duration = Duration::from_secs(30 * 60);
const RESCAN_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);
const WRITE_BUDGET_PER_HOUR: u64 = 16 * 1024 * 1024;
const RESCAN_REASON: &str = "fsevents_dropped";
const RESCAN_WRITE_SHARE: f64 = 0.6;
const RESCAN_DEFER_CHECK_SECS: u32 = 30;
const WRITE_SPAN: Duration = Duration::from_secs(60 * 60);
const RESCAN_RUN_LIMIT: Duration = Duration::from_secs(10 * 60);
const SUSTAIN: Duration = Duration::from_secs(10 * 60);
const CPU_TICKS_OF_TEN: usize = 7;
const BUSY_DIR_READS: u64 = 5_000;
const TRIP_AFTER_TICKS: u32 = 2;
const HEALTHY_RESET_SECS: i64 = 2 * 60 * 60;

enum State {
    Building,
    Ready(Arc<Mutex<Index>>),
    Failed(String),
}

struct Vol {
    mount: PathBuf,
    state: State,
    info: Option<VolumeStatus>,
    started: Option<Instant>,
    guard: Arc<VolGuard>,
}

#[derive(Clone)]
struct HealthSnapshot {
    overall: Health,
    volumes: Vec<(String, Health)>,
    details: Vec<String>,
}

#[derive(Clone, PartialEq)]
enum Mode {
    Running,
    Disabled,
    Paused {
        until: i64,
        minutes: u64,
        reason: String,
    },
    Off {
        trips: u32,
        reason: String,
    },
}

static VOLUMES: Mutex<Vec<Vol>> = Mutex::new(Vec::new());
static HEALTH: Mutex<Option<HealthSnapshot>> = Mutex::new(None);
static MODE: Mutex<Mode> = Mutex::new(Mode::Disabled);
static LAST_FAILURE: Mutex<Option<String>> = Mutex::new(None);
static LADDER: Mutex<Ladder> = Mutex::new(Ladder::new());
static START: Once = Once::new();
static WRITES: Mutex<CounterWindow> = Mutex::new(CounterWindow::new());
static WRITE_HOLD: AtomicBool = AtomicBool::new(false);
static OWNER: AtomicBool = AtomicBool::new(false);
static FIRST_SEARCH_LOGGED: AtomicBool = AtomicBool::new(false);
static STOP_NOW: AtomicBool = AtomicBool::new(false);
static SESSION: AtomicU64 = AtomicU64::new(0);
static NEXT_FLAG_CHECK_MS: AtomicU64 = AtomicU64::new(0);
static SESSION_SCOPE: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
static PAUSE_SETTINGS: Mutex<String> = Mutex::new(String::new());
static KEYS_CACHE: Mutex<Option<(Instant, String, String)>> = Mutex::new(None);
static SESSION_STARTED: Mutex<Option<Instant>> = Mutex::new(None);
const ENV_RESTART_GAP: Duration = Duration::from_secs(5 * 60);
static SCOPE_LABEL: Mutex<String> = Mutex::new(String::new());
static RESCOPE: AtomicBool = AtomicBool::new(false);
static SUPERVISOR: Signal = Signal::new();
static MONITOR: Signal = Signal::new();

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn written_last_hour() -> Option<u64> {
    let latest = procstats::read()?.written?;
    Some(lock(&WRITES).push(Instant::now(), latest, WRITE_SPAN))
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => dir_bytes(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn stop_requested(host: &dyn Host) -> bool {
    if STOP_NOW.load(Ordering::Relaxed) {
        return true;
    }
    let now = epoch().elapsed().as_millis() as u64;
    let due = NEXT_FLAG_CHECK_MS.load(Ordering::Relaxed);
    if now >= due
        && NEXT_FLAG_CHECK_MS
            .compare_exchange(due, now + 1000, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        if !host.enabled() {
            STOP_NOW.store(true, Ordering::SeqCst);
            return true;
        }
        if let Some(change) = scope_changed(host) {
            RESCOPE.store(change == ScopeChange::Settings, Ordering::SeqCst);
            STOP_NOW.store(true, Ordering::SeqCst);
            return true;
        }
    }
    false
}

struct VolGuard {
    host: &'static dyn Host,
    mount: PathBuf,
    started: AtomicU32,
    baseline: AtomicU32,
    running_since: Mutex<Option<Instant>>,
    ready: AtomicBool,
    deferred: Mutex<Option<Instant>>,
    cut: AtomicBool,
}

impl VolGuard {
    fn new(host: &'static dyn Host, mount: &Path) -> Arc<VolGuard> {
        Arc::new(VolGuard {
            host,
            mount: std::fs::canonicalize(mount).unwrap_or_else(|_| mount.to_path_buf()),
            started: AtomicU32::new(0),
            baseline: AtomicU32::new(0),
            running_since: Mutex::new(None),
            ready: AtomicBool::new(false),
            deferred: Mutex::new(None),
            cut: AtomicBool::new(false),
        })
    }

    fn crawl_began(&self) {
        self.started.fetch_add(1, Ordering::Relaxed);
        *self.running_since.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    fn crawl_ended(&self) {
        *self.running_since.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn rescans_begun(&self) -> u32 {
        self.started
            .load(Ordering::Relaxed)
            .saturating_sub(self.baseline.load(Ordering::Relaxed))
    }

    fn crawl_running_for(&self) -> Option<Duration> {
        self.running_since
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|at| at.elapsed())
    }

    fn deferred_for(&self) -> Option<Duration> {
        self.deferred
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|at| at.elapsed())
    }

    fn rescan_hold(&self) -> Option<Duration> {
        let held = || self.deferred.lock().unwrap_or_else(|e| e.into_inner());
        let host = self.host;
        let headroom = if stop_requested(host) {
            None
        } else {
            let budget = host.limits().write_mb_per_hour * 1024.0 * 1024.0;
            written_last_hour().and_then(|written| {
                let cost = dir_bytes(&state_dir(host, &self.mount)).min((budget * 0.5) as u64);
                (written as f64 + cost as f64 > budget * RESCAN_WRITE_SHARE)
                    .then_some((written, cost, budget))
            })
        };
        let Some((written, cost, budget)) = headroom else {
            if held().take().is_some() {
                host.report(
                    Level::Info,
                    "fsindex.rescan_resumed",
                    json!({"volume": self.mount.to_string_lossy(), "reason": RESCAN_REASON}),
                );
            }
            return None;
        };
        if held().replace(Instant::now()).is_none() {
            host.report(
                Level::Info,
                "fsindex.rescan_deferred",
                json!({
                    "reason": RESCAN_REASON,
                    "volume": self.mount.to_string_lossy(),
                    "written_last_hour_mb": written / (1024 * 1024),
                    "rescan_cost_mb": cost / (1024 * 1024),
                    "budget_mb": (budget / (1024.0 * 1024.0)) as u64,
                }),
            );
        }
        Some(Duration::from_secs(u64::from(RESCAN_DEFER_CHECK_SECS)))
    }

    fn was_cut(&self) -> bool {
        self.cut.load(Ordering::Relaxed)
    }
}

struct Guarded {
    inner: Arc<dyn Backend>,
    guard: Arc<VolGuard>,
}

impl Backend for Guarded {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn check_supported(&self) -> rightkit_fsindex::Result<()> {
        self.inner.check_supported()
    }

    fn stat(&self, path: &Path) -> std::io::Result<EntryData> {
        self.inner.stat(path)
    }

    fn crawl(
        &self,
        root: &Path,
        excludes: &Excludes,
        threads: usize,
        sink: &mut dyn FnMut(Listing),
    ) {
        self.crawl_until(
            root,
            excludes,
            threads,
            &{
                let host = self.guard.host;
                StopCheck::new(move || stop_requested(host))
            },
            sink,
        );
    }

    fn crawl_until(
        &self,
        root: &Path,
        excludes: &Excludes,
        threads: usize,
        stop: &StopCheck,
        sink: &mut dyn FnMut(Listing),
    ) {
        let full = root == self.guard.mount;
        if full && self.guard.ready.load(Ordering::Relaxed) {
            self.guard.host.report(
                Level::Info,
                "fsindex.rescan_started",
                json!({"volume": self.guard.mount.to_string_lossy(), "reason": RESCAN_REASON}),
            );
        }
        if full {
            self.guard.crawl_began();
        }
        self.inner.crawl_until(root, excludes, threads, stop, sink);
        if stop.stopped() {
            self.guard.cut.store(true, Ordering::Relaxed);
        }
        if full {
            self.guard.crawl_ended();
        }
    }

    fn list_dir(&self, dir: &Path, excludes: &Excludes) -> std::io::Result<Listing> {
        if stop_requested(self.guard.host) {
            self.guard.cut.store(true, Ordering::Relaxed);
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "the file index is stopping",
            ));
        }
        self.inner.list_dir(dir, excludes)
    }

    fn watch(
        &self,
        roots: &[PathBuf],
        since: Option<u64>,
        latency: Duration,
        tx: Sender<WatchMsg>,
    ) -> rightkit_fsindex::Result<Box<dyn Watcher>> {
        self.inner.watch(roots, since, latency, tx)
    }

    fn current_event_id(&self) -> u64 {
        self.inner.current_event_id()
    }

    fn has_full_disk_access(&self) -> bool {
        self.inner.has_full_disk_access()
    }
}

fn release_heap() {
    rightkit_sysmem::release_free_memory();
}

static WAS_CRAWLING: AtomicBool = AtomicBool::new(false);

fn memory() -> Option<(u64, u64)> {
    rightkit_sys::darwin::task_memory()
}

fn mem_fields() -> String {
    const MB: f64 = 1024.0 * 1024.0;
    match memory() {
        Some((footprint, rss)) => {
            format!(
                "footprint_mb={:.1} rss_mb={:.1}",
                footprint as f64 / MB,
                rss as f64 / MB
            )
        }
        None => "footprint_mb=? rss_mb=?".to_string(),
    }
}

fn is_startup(host: &dyn Host, mount: &Path) -> bool {
    mount.as_os_str() == "/" || is_home(host, mount)
}

fn is_home(host: &dyn Host, mount: &Path) -> bool {
    mount == host.home()
}

fn scope_roots(host: &dyn Host) -> Vec<PathBuf> {
    if host.whole_disk() {
        return whole_disk_mounts(host);
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let home = host.home();
    if home.parent().is_some() {
        out.push(home);
    }
    let apps = PathBuf::from("/Applications");
    if apps.is_dir() {
        out.push(apps);
    }
    for entry in host.chosen_volumes().unwrap_or_default() {
        let path = PathBuf::from(entry.trim_end_matches('/'));
        let path = if path.as_os_str().is_empty() {
            continue;
        } else {
            path
        };
        if !path.is_absolute() || !path.is_dir() {
            continue;
        }
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if path.parent().is_none() {
            continue;
        }
        if path == Path::new("/System")
            || path.starts_with("/System/Volumes")
            || path == Path::new("/private")
            || path == Path::new("/dev")
        {
            continue;
        }
        if out
            .iter()
            .any(|r| path.starts_with(r) || r.starts_with(&path))
        {
            continue;
        }
        out.push(path);
    }
    out
}

fn whole_disk_mounts(host: &dyn Host) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for mount in host.mounts() {
        let internal = mount == "/";
        if !internal && !mount.starts_with("/Volumes/") {
            continue;
        }
        if mount.contains("com.apple.") || out.iter().any(|m| m.as_os_str() == mount.as_str()) {
            continue;
        }
        if !internal && host.is_disk_image(&mount) {
            continue;
        }
        out.push(PathBuf::from(mount));
    }
    out.sort_by_key(|m| m.as_os_str() != "/");
    out
}

fn scope_label(host: &dyn Host, roots: &[PathBuf]) -> String {
    let excluded = roots
        .first()
        .map(|r| exclude_patterns(host, r).len())
        .unwrap_or_else(|| {
            host.exclude_setting()
                .map_or(DEFAULT_EXCLUDES.len(), |l| l.len())
        });
    policy::scope_label(roots, excluded, host.whole_disk(), &|mount| {
        is_home(host, mount)
    })
}

fn settings_key(host: &dyn Host) -> String {
    format!(
        "whole={}|volumes={:?}|excludes={:?}",
        host.whole_disk(),
        host.chosen_volumes(),
        host.exclude_setting()
    )
}

fn env_key(host: &dyn Host) -> String {
    let mut key = String::new();
    for r in &scope_roots(host) {
        key.push_str(&format!("|root={}", r.display()));
        let dev = std::fs::metadata(r).map(|m| m.dev()).ok();
        key.push_str(&format!("|dev={dev:?}"));
        key.push_str(&format!("|ignore={:?}", ignore_stamp(host, r)));
    }
    key
}

fn scope_keys(host: &dyn Host) -> (String, String) {
    let mut cache = lock(&KEYS_CACHE);
    if let Some((at, settings, env)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(5) {
            return (settings.clone(), env.clone());
        }
    }
    let (settings, env) = (settings_key(host), env_key(host));
    *cache = Some((Instant::now(), settings.clone(), env.clone()));
    (settings, env)
}

fn scope_changed(host: &dyn Host) -> Option<ScopeChange> {
    let (built_settings, built_env) = lock(&SESSION_SCOPE).clone();
    if built_settings.is_empty() {
        return None;
    }
    let (settings, env) = scope_keys(host);
    if settings != built_settings {
        return Some(ScopeChange::Settings);
    }
    if env != built_env {
        let due = lock(&SESSION_STARTED).is_none_or(|t| t.elapsed() >= ENV_RESTART_GAP);
        if due {
            return Some(ScopeChange::Env);
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum ScopeChange {
    Settings,
    Env,
}

fn ignore_stamp(host: &dyn Host, root: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(root.join(host.ignore_file()))
        .and_then(|m| m.modified())
        .ok()
}

fn read_ignore(host: &dyn Host, root: &Path) -> Option<String> {
    match policy::read_ignore_file(root, host.ignore_file()) {
        policy::IgnoreRead::Absent => None,
        policy::IgnoreRead::Skipped(reason) => {
            host.report(
                Level::Info,
                "fsindex.ignore_skipped",
                json!({"root": root.display().to_string(), "reason": reason}),
            );
            None
        }
        policy::IgnoreRead::Text(text) => Some(text),
    }
}

fn exclude_patterns(host: &dyn Host, root: &Path) -> Vec<String> {
    policy::exclude_patterns(host.exclude_setting(), read_ignore(host, root).as_deref())
}

fn state_name(host: &dyn Host, mount: &Path) -> String {
    if mount.as_os_str() == "/" {
        return "root".to_string();
    }
    if is_home(host, mount) {
        return "home".to_string();
    }
    if mount == Path::new("/Applications") {
        return "applications".to_string();
    }
    let text = mount.to_string_lossy();
    let name: String = text
        .trim_start_matches("/Volumes/")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("vol-{name}")
}

fn state_dir(host: &dyn Host, mount: &Path) -> PathBuf {
    host.store_root().join(state_name(host, mount))
}

fn set_state(mount: &Path, state: State, info: Option<VolumeStatus>) {
    let mut vols = lock(&VOLUMES);
    if let Some(vol) = vols.iter_mut().find(|v| v.mount == mount) {
        if matches!(state, State::Ready(_)) {
            *lock(&LAST_FAILURE) = None;
        }
        vol.state = state;
        vol.info = info;
    }
}

fn build_one(host: &'static dyn Host, mount: PathBuf) {
    let guard = {
        let mut vols = lock(&VOLUMES);
        match vols.iter_mut().find(|v| v.mount == mount) {
            Some(vol) => {
                vol.started = Some(Instant::now());
                vol.guard.clone()
            }
            None => return,
        }
    };
    host.log(&format!(
        "fsindex crawl start volume={} {}",
        mount.display(),
        mem_fields()
    ));
    host.report(
        Level::Info,
        "fsindex.crawl_start",
        json!({"volume": mount.to_string_lossy()}),
    );
    let mut config = Config::new(vec![mount.clone()]);
    config.state_dir = Some(state_dir(host, &mount));
    config.allow_consent_prompts = false;
    config.include_protected = false;
    config.watch = true;
    if let Some(dir) = &config.state_dir {
        config.exclude.push(dir.clone());
    }
    config.exclude.push(host.private_dir());
    config.crawl_threads = 2;
    config.exclude_patterns = exclude_patterns(host, &mount);
    config.watch_latency = Duration::from_secs(2);
    config.change_coalesce = Duration::from_secs(5);
    config.relist_min_interval = Duration::from_secs(30);
    config.relist_max_interval = config.relist_min_interval;
    config.rescan_cooldown = RESCAN_COOLDOWN;
    config.write_budget = Some(WriteBudgetConfig::new(WRITE_BUDGET_PER_HOUR));
    config.stop = Some(StopCheck::new(move || stop_requested(host)));
    let gate = guard.clone();
    config.rescan_gate = Some(RescanGate::new(move || gate.rescan_hold()));
    if let Some(dir) = &config.state_dir {
        host.gone("create_dir_all", std::fs::create_dir_all(dir));
    }
    let backend: Arc<dyn Backend> = Arc::new(Guarded {
        inner: backend::default_backend(),
        guard: guard.clone(),
    });
    let started = Instant::now();
    match Index::open_with_backend(config, backend) {
        Ok(index) => {
            if stop_requested(host) || guard.was_cut() {
                drop(index);
                if guard.was_cut() {
                    wipe_state(host, &mount, "crawl stopped");
                }
                host.log(&format!("fsindex crawl stopped volume={}", mount.display()));
                host.report(
                    Level::Info,
                    "fsindex.crawl_stopped",
                    json!({"volume": mount.to_string_lossy()}),
                );
                return;
            }
            guard
                .baseline
                .store(guard.started.load(Ordering::Relaxed), Ordering::Relaxed);
            guard.ready.store(true, Ordering::Relaxed);
            let open_ms = started.elapsed().as_millis() as u64;
            release_heap();
            let status = index.status();
            let unreadable = status.unreadable_count.max(status.unreadable_dirs.len());
            let roots_readable = status.roots.iter().all(|r| r.readable);
            let partial = !status.full_disk_access
                || unreadable > 0
                || !status.skipped_dirs.is_empty()
                || !roots_readable;
            let crawl_ms = status.crawl_time.as_millis() as u64;
            host.log(&format!(
                "fsindex crawl end volume={} entries={} crawl_ms={} open_ms={} resumed={} full_disk_access={} unreadable_dirs={} {}",
                mount.display(),
                status.entries,
                crawl_ms,
                open_ms,
                status.resumed_from_snapshot,
                status.full_disk_access,
                unreadable,
                mem_fields()
            ));
            host.report(
                Level::Info,
                "fsindex.crawl_end",
                json!({
                    "volume": mount.to_string_lossy(),
                    "entries": status.entries,
                    "crawl_ms": crawl_ms,
                    "resumed": status.resumed_from_snapshot,
                    "partial": partial,
                }),
            );
            let info = VolumeStatus {
                mount_point: mount.to_string_lossy().into_owned(),
                state: "ready".into(),
                entries: status.entries,
                crawl_ms,
                resumed_from_snapshot: status.resumed_from_snapshot,
                full_disk_access: status.full_disk_access,
                partial,
                unreadable_dirs: unreadable,
                error: None,
                health: None,
            };
            let index = Arc::new(Mutex::new(index));
            let changes = index_lock(&index).subscribe();
            let weak = Arc::downgrade(&index);
            spawned(
                host,
                std::thread::Builder::new()
                    .name(format!("{}-changes", host.thread_name()))
                    .spawn(move || {
                        host.index_thread();
                        change_feed(host, weak, changes)
                    }),
            );
            set_state(&mount, State::Ready(index), Some(info));
        }
        Err(error) => {
            host.log(&format!(
                "fsindex crawl failed volume={} error={error}",
                mount.display()
            ));
            host.report(
                Level::Error,
                "fsindex.crawl_failed",
                json!({"volume": mount.to_string_lossy(), "error": error.to_string()}),
            );
            set_state(&mount, State::Failed(error.to_string()), None);
        }
    }
}

fn spawned<T>(host: &dyn Host, result: std::io::Result<T>) {
    if let Err(error) = result {
        host.spawn_failed(error);
    }
}

/// Starts the supervisor and its health monitor once per process. An owner persists the breaker
/// and may trip it; a second process that only reads the index is not one.
pub fn start(host: &'static dyn Host, owner: bool) {
    START.call_once(|| {
        OWNER.store(owner, Ordering::SeqCst);
        if owner {
            *lock(&LADDER) = load_ladder(host);
        }
        spawned(
            host,
            std::thread::Builder::new()
                .name(host.thread_name().into())
                .spawn(move || {
                    host.index_thread();
                    supervise(host)
                }),
        );
        spawned(
            host,
            std::thread::Builder::new()
                .name(format!("{}-health", host.thread_name()))
                .spawn(move || health_monitor(host)),
        );
    });
}

fn set_mode(mode: Mode) {
    let changed = {
        let mut current = lock(&MODE);
        let changed = *current != mode;
        *current = mode;
        changed
    };
    if changed {
        MONITOR.notify();
    }
}

fn current_mode() -> Mode {
    lock(&MODE).clone()
}

fn ladder_from(bytes: Option<Vec<u8>>) -> Ladder {
    let saved = bytes.and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let Some(saved) = saved else {
        return Ladder::new();
    };
    Ladder {
        trips: saved["trips"].as_u64().unwrap_or(0) as u32,
        paused_until: saved["pausedUntil"].as_i64(),
        pause_minutes: saved["pauseMinutes"].as_u64().unwrap_or(0),
        auto_off: saved["autoOff"].as_bool().unwrap_or(false),
        reason: saved["reason"].as_str().unwrap_or("").to_string(),
    }
}

fn ladder_body(ladder: &Ladder) -> serde_json::Value {
    json!({
        "trips": ladder.trips,
        "pausedUntil": ladder.paused_until,
        "pauseMinutes": ladder.pause_minutes,
        "autoOff": ladder.auto_off,
        "reason": ladder.reason,
    })
}

fn load_ladder(host: &dyn Host) -> Ladder {
    ladder_from(host.load_ladder())
}

fn save_ladder(host: &dyn Host, ladder: &Ladder) {
    if !OWNER.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(&ladder_body(ladder)) {
        host.save_ladder(&bytes);
    }
}

fn gate(host: &dyn Host, previous_flag: &mut bool) -> Option<Duration> {
    let flag = host.enabled();
    let reenabled = flag && !*previous_flag;
    *previous_flag = flag;
    let mut ladder = lock(&LADDER);
    if reenabled && ladder.is_tripped() {
        host.report(
            Level::Info,
            "fsindex.ladder_reset",
            json!({"reason": "switched on again"}),
        );
        *ladder = Ladder::new();
        save_ladder(host, &ladder);
    }
    if ladder.auto_off {
        set_mode(Mode::Off {
            trips: ladder.trips,
            reason: ladder.reason.clone(),
        });
        return Some(Duration::from_secs(if flag { 60 } else { 15 }));
    }
    if !flag {
        set_mode(Mode::Disabled);
        return Some(Duration::from_secs(15));
    }
    if ladder.paused_until.is_some() {
        let key = settings_key(host);
        let mut recorded = lock(&PAUSE_SETTINGS);
        if recorded.is_empty() {
            *recorded = key;
        } else if *recorded != key {
            recorded.clear();
            host.report(
                Level::Info,
                "fsindex.ladder_reset",
                json!({"reason": "scope changed while paused"}),
            );
            *ladder = Ladder::new();
            save_ladder(host, &ladder);
            WRITE_HOLD.store(false, Ordering::SeqCst);
            lock(&WRITES).clear();
            return None;
        }
    } else {
        lock(&PAUSE_SETTINGS).clear();
    }
    if let Some(until) = ladder.paused_until {
        let now = now_secs();
        if now < until {
            set_mode(Mode::Paused {
                until,
                minutes: ladder.pause_minutes,
                reason: ladder.reason.clone(),
            });
            return Some(Duration::from_secs(
                u64::try_from((until - now).clamp(1, 30)).unwrap_or(30),
            ));
        }
        if WRITE_HOLD.load(Ordering::SeqCst) {
            let budget = host.limits().write_mb_per_hour * 1024.0 * 1024.0;
            if written_last_hour().is_some_and(|w| w as f64 >= budget) {
                set_mode(Mode::Paused {
                    until: now + 30,
                    minutes: ladder.pause_minutes,
                    reason: ladder.reason.clone(),
                });
                return Some(Duration::from_secs(30));
            }
            WRITE_HOLD.store(false, Ordering::SeqCst);
        }
        ladder.paused_until = None;
        save_ladder(host, &ladder);
        host.report(
            Level::Info,
            "fsindex.resume",
            json!({"trips": ladder.trips}),
        );
    }
    None
}

fn supervise(host: &'static dyn Host) {
    rightkit_sys::thread::low_priority();
    let mut previous_flag = true;
    let mut panics: u32 = 0;
    loop {
        match gate(host, &mut previous_flag) {
            Some(wait) => SUPERVISOR.wait(wait),
            None => {
                let began = Instant::now();
                let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| run_session(host)));
                if let Err(payload) = outcome {
                    if began.elapsed() > Duration::from_secs(3600) {
                        panics = 0;
                    }
                    panics += 1;
                    let message = payload
                        .downcast_ref::<&str>()
                        .map(|m| (*m).to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unknown panic".into());
                    let message: String = message.chars().take(300).collect();
                    host.report(
                        Level::Error,
                        "fsindex.panic",
                        json!({"reason": "fsindex.panic", "panics": panics, "error": message}),
                    );
                    drop(std::mem::take(&mut *lock(&VOLUMES)));
                    *lock(&LAST_FAILURE) = Some(format!(
                        "the index stopped unexpectedly ({message}); the supervisor restarts it after a wait"
                    ));
                    if panics > PANIC_RESTARTS {
                        set_mode(Mode::Off {
                            trips: panics,
                            reason: "fsindex.panic".into(),
                        });
                        panics = 0;
                        while host.enabled() {
                            SUPERVISOR.wait(Duration::from_secs(60));
                        }
                    } else {
                        let backoff = 60u64 << (panics - 1).min(5);
                        SUPERVISOR.wait(Duration::from_secs(backoff.min(1800)));
                    }
                }
            }
        }
    }
}

const PANIC_RESTARTS: u32 = 3;

fn run_session(host: &'static dyn Host) {
    let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    STOP_NOW.store(false, Ordering::SeqCst);
    NEXT_FLAG_CHECK_MS.store(0, Ordering::SeqCst);
    set_mode(Mode::Running);
    RESCOPE.store(false, Ordering::SeqCst);
    {
        let (settings, env) = (settings_key(host), env_key(host));
        *lock(&KEYS_CACHE) = Some((Instant::now(), settings.clone(), env.clone()));
        *lock(&SESSION_SCOPE) = (settings, env);
    }
    *lock(&SESSION_STARTED) = Some(Instant::now());
    let mounts = scope_roots(host);
    if mounts.is_empty() {
        *lock(&LAST_FAILURE) = Some(host.empty_scope_note());
    }
    *lock(&SCOPE_LABEL) = scope_label(host, &mounts);
    {
        let mut vols = lock(&VOLUMES);
        vols.clear();
        for mount in &mounts {
            vols.push(Vol {
                mount: mount.clone(),
                state: State::Building,
                info: None,
                started: None,
                guard: VolGuard::new(host, mount),
            });
        }
    }
    host.report(
        Level::Info,
        "fsindex.session_start",
        json!({"session": session, "volumes": mounts.len(), "scope": lock(&SCOPE_LABEL).clone()}),
    );
    remove_orphan_stores(host, &mounts);
    for mount in mounts {
        if stop_requested(host) {
            break;
        }
        build_one(host, mount);
    }
    while !stop_requested(host) {
        SUPERVISOR.wait(Duration::from_secs(5));
    }
    let begun = Instant::now();
    teardown(host);
    *lock(&SESSION_SCOPE) = (String::new(), String::new());
    if RESCOPE.swap(false, Ordering::SeqCst) {
        host.report(
            Level::Info,
            "fsindex.ladder_reset",
            json!({"reason": "scope changed", "scope": lock(&SCOPE_LABEL).clone()}),
        );
        let mut ladder = lock(&LADDER);
        *ladder = Ladder::new();
        save_ladder(host, &ladder);
        WRITE_HOLD.store(false, Ordering::SeqCst);
        lock(&WRITES).clear();
    }
    host.report(
        Level::Info,
        "fsindex.session_end",
        json!({"session": session, "teardown_ms": begun.elapsed().as_millis() as u64}),
    );
}

fn teardown(host: &dyn Host) {
    let taken: Vec<Vol> = std::mem::take(&mut *lock(&VOLUMES));
    for vol in taken {
        let Vol {
            mount,
            state,
            guard,
            ..
        } = vol;
        if let State::Ready(index) = state {
            drop_index(host, index);
        }
        if guard.was_cut() {
            wipe_state(host, &mount, "index stopped");
        }
    }
}

fn remove_orphan_stores(host: &dyn Host, mounts: &[PathBuf]) {
    let base = host.store_root();
    let Ok(base_real) = base.canonicalize() else {
        return;
    };
    let whole = host.whole_disk();
    let mut keep: Vec<String> = mounts.iter().map(|m| state_name(host, m)).collect();
    if whole {
        keep.push("root".to_string());
    } else {
        keep.push("home".to_string());
        keep.push("applications".to_string());
        for entry in host.chosen_volumes().unwrap_or_default() {
            let path = PathBuf::from(entry.trim_end_matches('/'));
            if path.as_os_str().is_empty() || !path.is_absolute() {
                continue;
            }
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            keep.push(state_name(host, &path));
        }
    }
    let Ok(entries) = std::fs::read_dir(&base_real) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours =
            matches!(name.as_str(), "root" | "home" | "applications") || name.starts_with("vol-");
        if !ours || keep.contains(&name) || (whole && name.starts_with("vol-")) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let Ok(real) = entry.path().canonicalize() else {
            continue;
        };
        if real.parent() != Some(base_real.as_path()) {
            continue;
        }
        let bytes = dir_bytes(&real);
        match host.remove_tree(&real) {
            Ok(()) => host.report(
                Level::Info,
                "fsindex.store_removed",
                json!({"name": name, "bytes": bytes}),
            ),
            Err(error) => host.report(
                Level::Error,
                "fsindex.state_delete_failed",
                json!({"volume": name, "why": "orphan store", "error": error.to_string()}),
            ),
        }
    }
}

fn wipe_state(host: &dyn Host, mount: &Path, why: &str) {
    match host.remove_tree(&state_dir(host, mount)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => host.report(
            Level::Error,
            "fsindex.state_delete_failed",
            json!({"volume": mount.to_string_lossy(), "why": why, "error": error.to_string()}),
        ),
    }
}

fn drop_index(host: &dyn Host, mut index: Arc<Mutex<Index>>) {
    let mut waited = 0u32;
    loop {
        match Arc::try_unwrap(index) {
            Ok(mutex) => {
                drop(mutex.into_inner().unwrap_or_else(|e| e.into_inner()));
                return;
            }
            Err(still_shared) => {
                index = still_shared;
                rightkit_wait::named("fsindex drop_index pause").settle(Duration::from_millis(50));
                waited += 1;
                if waited == 600 {
                    host.report(
                        Level::Warn,
                        "fsindex.teardown_waiting",
                        json!({"waited_s": 30}),
                    );
                }
            }
        }
    }
}

fn trip(host: &dyn Host, reason: &str, session: u64) {
    if !OWNER.load(Ordering::SeqCst)
        || SESSION.load(Ordering::SeqCst) != session
        || STOP_NOW.load(Ordering::SeqCst)
    {
        return;
    }
    {
        let mut ladder = lock(&LADDER);
        let limits = host.limits();
        ladder.trip(reason, limits.max_trips, limits.pause_minutes, now_secs());
        if ladder.auto_off {
            host.report(
                Level::Error,
                "fsindex.off",
                json!({"trips": ladder.trips, "reason": reason}),
            );
        } else {
            host.report(
                Level::Warn,
                "fsindex.pause",
                json!({"trips": ladder.trips, "minutes": ladder.pause_minutes, "reason": reason}),
            );
        }
        save_ladder(host, &ladder);
        if ladder.auto_off && host.enabled() {
            host.switch_off();
        }
    }
    STOP_NOW.store(true, Ordering::SeqCst);
    SUPERVISOR.notify();
}

struct RescanSignals {
    full_rescans: u32,
    backoff_ms: u64,
    coalesced: u64,
    relists_pending: usize,
    rescan_pending: bool,
}

fn rescan_signals(status: &Status) -> RescanSignals {
    RescanSignals {
        full_rescans: status.full_rescans,
        backoff_ms: status.rescan_backoff_ms,
        coalesced: status.rescans_coalesced,
        relists_pending: status.relists_pending,
        rescan_pending: status.rescan_pending,
    }
}

struct VolumeWatch {
    rescans: RescanWindow,
    health: Health,
    backing_off: bool,
}

struct Monitor {
    volumes: HashMap<PathBuf, VolumeWatch>,
    window: Window,
    reads: CounterWindow,
    session: u64,
    overall: Health,
    write_failed: bool,
    unhealthy_ticks: u32,
    write_armed: bool,
}

struct Seen {
    mount: PathBuf,
    building_for: Option<Duration>,
    index: Option<Arc<Mutex<Index>>>,
    failed: bool,
    guard: Arc<VolGuard>,
}

struct Reason {
    text: String,
    trips: bool,
    writes: bool,
}

fn mode_name(mode: &Mode) -> &'static str {
    match mode {
        Mode::Running => "running",
        Mode::Disabled => "disabled",
        Mode::Paused { .. } => "paused",
        Mode::Off { .. } => "off",
    }
}

fn mode_reasons(host: &dyn Host, mode: &Mode) -> Vec<String> {
    match mode {
        Mode::Paused {
            minutes, reason, ..
        } => vec![format!("paused for {minutes} min after {reason}")],
        Mode::Off { trips, reason } => vec![host.off_note(*trips, reason)],
        Mode::Running | Mode::Disabled => Vec::new(),
    }
}

fn health_tick(host: &dyn Host, monitor: &mut Monitor) {
    let now = Instant::now();
    let unix = now_secs();
    let session = SESSION.load(Ordering::SeqCst);
    let written_hour = written_last_hour();
    if session != monitor.session {
        monitor.session = session;
        monitor.volumes.clear();
        monitor.reads.clear();
        monitor.window = Window::new(61);
        monitor.unhealthy_ticks = 0;
    }
    let mode = current_mode();
    let seen: Vec<Seen> = lock(&VOLUMES)
        .iter()
        .map(|v| Seen {
            mount: v.mount.clone(),
            building_for: match &v.state {
                State::Building => v.started.map(|s| s.elapsed()),
                _ => None,
            },
            index: match &v.state {
                State::Ready(index) => Some(index.clone()),
                _ => None,
            },
            failed: matches!(v.state, State::Failed(_)),
            guard: v.guard.clone(),
        })
        .collect();
    if seen.is_empty() && mode == Mode::Running {
        return;
    }
    let all_settled = !seen.is_empty() && seen.iter().all(|v| v.index.is_some() || v.failed);
    if all_settled {
        if let Some(sample) = procstats::read() {
            monitor.window.push(sample);
        }
    } else {
        monitor.window = Window::new(61);
        monitor.reads.clear();
    }
    let mut reasons: Vec<Reason> = Vec::new();
    let mut volume_health: Vec<(String, Health)> = Vec::new();
    let mut reads_total = 0u64;
    let mut resident_total = 0u64;
    let mut heap_total = 0u64;
    let mut backoff_folders_total = 0u64;
    let mut entries_total = 0u64;
    let mut crawling = false;
    let mut details: Vec<String> = Vec::new();
    let now_crawling = seen
        .iter()
        .any(|v| v.building_for.is_some() || v.guard.crawl_running_for().is_some());
    if WAS_CRAWLING.swap(now_crawling, Ordering::Relaxed) && !now_crawling {
        release_heap();
    }
    for item in seen {
        let name = item.mount.to_string_lossy().into_owned();
        crawling |= item.building_for.is_some() || item.guard.crawl_running_for().is_some();
        let watch = monitor
            .volumes
            .entry(item.mount)
            .or_insert_with(|| VolumeWatch {
                backing_off: false,
                rescans: RescanWindow::new(),
                health: healthy_since(unix),
            });
        let mut volume_reasons: Vec<Reason> = Vec::new();
        if let Some(index) = item.index {
            let status = index.lock().unwrap_or_else(|e| e.into_inner()).status();
            let signals = rescan_signals(&status);
            reads_total += status.dir_reads_total;
            resident_total += status.resident_bytes.mapped + status.resident_bytes.heap;
            heap_total += status.resident_bytes.heap;
            backoff_folders_total += status.backoff_folders as u64;
            entries_total += status.entries as u64;
            let begun = item.guard.rescans_begun();
            if watch.rescans.repeating(
                now,
                begun,
                signals.full_rescans,
                RESCAN_WINDOW,
                RESCAN_LIMIT,
            ) {
                volume_reasons.push(Reason {
                    text: format!("crawl repeating on {name}"),
                    trips: true,
                    writes: false,
                });
            }
            if item
                .guard
                .crawl_running_for()
                .is_some_and(|d| d >= RESCAN_RUN_LIMIT)
            {
                volume_reasons.push(Reason {
                    text: format!("rescan too long on {name}"),
                    trips: true,
                    writes: false,
                });
            }
            let backing_off = signals.backoff_ms > 0;
            if backing_off && !watch.backing_off {
                host.report(
                    Level::Info,
                    "fsindex.backoff",
                    json!({"volume": name, "backoff_ms": signals.backoff_ms}),
                );
                host.publish_health(json!({
                    "state": monitor.overall.state,
                    "reasons": monitor.overall.reasons,
                    "since": monitor.overall.since,
                    "level": "info",
                    "event": "backoff",
                    "volume": name,
                    "backoff_ms": signals.backoff_ms,
                }));
            }
            watch.backing_off = backing_off;
            if signals.rescan_pending {
                details.push(format!("rescan pending on {name}"));
            }
            if let Some(held) = item.guard.deferred_for() {
                details.push(format!(
                    "rescan held back {} min on {name} until the disk write budget has room",
                    held.as_secs() / 60
                ));
            }
            if signals.relists_pending > 0 {
                details.push(format!(
                    "{} folder re-lists pending on {name}",
                    signals.relists_pending
                ));
            }
            if signals.backoff_ms > 0 {
                details.push(format!(
                    "crawl backing off {} s on {name}",
                    signals.backoff_ms / 1000
                ));
            }
            if signals.coalesced > 0 {
                details.push(format!(
                    "{} dropped-event reports coalesced on {name}",
                    signals.coalesced
                ));
            }
        } else if item.building_for.is_some_and(|d| d >= CRAWL_LIMIT) {
            volume_reasons.push(Reason {
                text: format!("crawl too long on {name}"),
                trips: false,
                writes: false,
            });
        }
        settle(
            &mut watch.health,
            volume_reasons.iter().map(|r| r.text.clone()).collect(),
            unix,
        );
        volume_health.push((name, watch.health.clone()));
        reasons.extend(volume_reasons);
    }
    INDEX_HEAP.store(heap_total, Ordering::Relaxed);
    INDEX_BACKOFF_FOLDERS.store(backoff_folders_total, Ordering::Relaxed);
    INDEX_ENTRIES.store(entries_total, Ordering::Relaxed);

    if mode == Mode::Running {
        if all_settled {
            let reads_delta = monitor.reads.push(now, reads_total, SUSTAIN);
            let busy = crawling || reads_delta >= BUSY_DIR_READS;
            let limits = host.limits();
            let limit = limits.cpu_percent;
            let label = host.process_label();
            let cpu_high = monitor
                .window
                .cpu_mean(SUSTAIN)
                .is_some_and(|mean| mean > limit)
                || monitor.window.cpu_intervals(10).is_some_and(|ticks| {
                    ticks.iter().filter(|c| **c > limit).count() >= CPU_TICKS_OF_TEN
                });
            if busy && cpu_high {
                reasons.push(Reason {
                    text: format!(
                        "{label} CPU above {limit:.0}% for {} min",
                        SUSTAIN.as_secs() / 60
                    ),
                    trips: true,
                    writes: false,
                });
            }
            let footprint_mb = limits.footprint_mb;
            let footprint_bytes = (footprint_mb * 1024.0 * 1024.0) as u64;
            if busy
                && monitor
                    .window
                    .footprint_min(SUSTAIN)
                    .is_some_and(|least| least > footprint_bytes)
                && resident_total >= footprint_bytes / 4
            {
                reasons.push(Reason {
                    text: format!("{label} memory above {footprint_mb:.0} MB"),
                    trips: true,
                    writes: false,
                });
            }
            let write_mb = limits.write_mb_per_hour;
            let over = written_hour.is_some_and(|w| w as f64 > write_mb * 1024.0 * 1024.0);
            if !over {
                monitor.write_armed = true;
            }
            if busy && over {
                reasons.push(Reason {
                    text: format!("{label} disk writes above {write_mb:.0} MB per hour"),
                    trips: monitor.write_armed,
                    writes: true,
                });
            }
        }

        if reasons.iter().any(|r| r.trips) {
            monitor.unhealthy_ticks += 1;
        } else {
            monitor.unhealthy_ticks = 0;
        }
        if monitor.unhealthy_ticks >= TRIP_AFTER_TICKS && host.limits().auto_pause {
            if let Some(first) = reasons.iter().find(|r| r.trips) {
                let for_writes = first.writes;
                if for_writes {
                    monitor.write_armed = false;
                }
                WRITE_HOLD.store(for_writes, Ordering::SeqCst);
                trip(host, &first.text, session);
            }
            monitor.unhealthy_ticks = 0;
        }
        if reasons.is_empty()
            && monitor.overall.state == "healthy"
            && unix - monitor.overall.since >= HEALTHY_RESET_SECS
        {
            let mut ladder = lock(&LADDER);
            if ladder.trips > 0 {
                host.report(
                    Level::Info,
                    "fsindex.ladder_reset",
                    json!({"reason": "healthy for two hours"}),
                );
                *ladder = Ladder::new();
                save_ladder(host, &ladder);
            }
        }
    }

    let mut all: Vec<String> = reasons.into_iter().map(|r| r.text).collect();
    all.extend(mode_reasons(host, &mode));
    if settle(&mut monitor.overall, all, unix) {
        let overall = &monitor.overall;
        host.log(&format!(
            "fsindex health {} reasons={}",
            overall.state,
            overall.reasons.join("; ")
        ));
        host.report(
            Level::Info,
            "fsindex.health",
            json!({"state": overall.state, "reasons": overall.reasons}),
        );
        host.publish_health(json!(overall));
        host.health_changed(&overall.state, &overall.reasons);
    }
    let file = json!({
        "state": monitor.overall.state,
        "reasons": monitor.overall.reasons,
        "since": monitor.overall.since,
        "updated": unix,
        "mode": mode_name(&mode),
        "details": details,
        "scope": lock(&SCOPE_LABEL).clone(),
    });
    let written = serde_json::to_vec(&file)
        .map_err(std::io::Error::other)
        .and_then(|body| host.write_health(&body));
    match written {
        Err(error) if !monitor.write_failed => {
            monitor.write_failed = true;
            host.log(&format!("fsindex health file write failed error={error}"));
            host.report(
                Level::Error,
                "fsindex.health_file_write_failed",
                json!({"error": error.to_string()}),
            );
        }
        Ok(()) => monitor.write_failed = false,
        Err(_) => {}
    }
    *lock(&HEALTH) = Some(HealthSnapshot {
        overall: monitor.overall.clone(),
        volumes: volume_health,
        details,
    });
}

fn health_monitor(host: &dyn Host) {
    rightkit_sys::thread::low_priority();
    let mut monitor = Monitor {
        volumes: HashMap::new(),
        window: Window::new(61),
        reads: CounterWindow::new(),
        session: 0,
        overall: healthy_since(now_secs()),
        write_failed: false,
        unhealthy_ticks: 0,
        write_armed: true,
    };
    loop {
        MONITOR.wait(HEALTH_TICK);
        health_tick(host, &mut monitor);
    }
}

fn ready(host: &dyn Host) -> Vec<(PathBuf, Arc<Mutex<Index>>)> {
    let vols = lock(&VOLUMES);
    let startup_ready = vols
        .iter()
        .any(|v| is_startup(host, &v.mount) && matches!(v.state, State::Ready(_)));
    if !startup_ready {
        return Vec::new();
    }
    vols.iter()
        .filter_map(|v| match &v.state {
            State::Ready(index) => Some((v.mount.clone(), index.clone())),
            _ => None,
        })
        .collect()
}

fn index_lock(index: &Arc<Mutex<Index>>) -> MutexGuard<'_, Index> {
    index.lock().unwrap_or_else(|e| e.into_inner())
}

fn change_feed(host: &dyn Host, index: Weak<Mutex<Index>>, changes: Receiver<ChangeBatch>) {
    loop {
        match changes.recv_timeout(Duration::from_secs(60)) {
            Ok(batch) => {
                if index.strong_count() == 0 || stop_requested(host) {
                    return;
                }
                publish_changes(host, &batch);
            }
            Err(RecvTimeoutError::Timeout) => {
                if index.strong_count() == 0 || stop_requested(host) {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn publish_changes(host: &dyn Host, batch: &ChangeBatch) {
    let folders: std::collections::BTreeSet<String> = batch
        .changes
        .iter()
        .map(|change| {
            change
                .path
                .parent()
                .unwrap_or(change.path.as_path())
                .to_string_lossy()
                .into_owned()
        })
        .take(500)
        .collect();
    let stale = batch.rescanned || batch.missed_batches > 0 || batch.changes_truncated;
    if folders.is_empty() && !stale {
        return;
    }
    host.changed(folders.into_iter().collect(), stale);
}

pub fn search(host: &dyn Host, query: &str, limit: usize, exts: &[String]) -> Option<Vec<Found>> {
    if query.trim().is_empty() {
        return None;
    }
    let indexes = ready(host);
    if indexes.is_empty() {
        return None;
    }
    let started = Instant::now();
    let mut hits: Vec<(i32, Found)> = Vec::new();
    for (_, index) in &indexes {
        let opts = SearchOptions { limit, scope: None };
        let Ok(found) = index_lock(index).search_with_extensions(query, &opts, exts) else {
            return None;
        };
        for hit in found {
            let name = hit.item.name.to_string_lossy().into_owned();
            let is_dir = hit.item.kind == EntryKind::Dir;
            hits.push((
                hit.score,
                Found {
                    path: hit.item.path,
                    name,
                    is_dir,
                    bytes: hit.item.size.allocated_unique,
                },
            ));
        }
    }
    hits.sort_by_key(|a| std::cmp::Reverse(a.0));
    hits.truncate(limit);
    if !FIRST_SEARCH_LOGGED.swap(true, Ordering::SeqCst) {
        host.log(&format!(
            "fsindex first search hits={} search_ms={} volumes={} {}",
            hits.len(),
            started.elapsed().as_millis(),
            indexes.len(),
            mem_fields()
        ));
    }
    Some(hits.into_iter().map(|(_, found)| found).collect())
}

pub fn sizes(host: &dyn Host, paths: &[String]) -> Vec<IndexedSize> {
    let indexes = ready(host);
    paths
        .iter()
        .map(|path| {
            let mut best: Option<IndexedSize> = None;
            for (mount, index) in &indexes {
                if !std::path::Path::new(path).starts_with(mount) {
                    continue;
                }
                if let Some(size) = index_lock(index).folder_size(path) {
                    best = Some(IndexedSize {
                        path: path.clone(),
                        known: true,
                        allocated: size.allocated,
                        allocated_unique: size.allocated_unique,
                        logical: size.logical,
                        files: size.files,
                    });
                    if mount.as_os_str() != "/" {
                        break;
                    }
                }
            }
            best.unwrap_or_else(|| IndexedSize::unknown(path))
        })
        .collect()
}

pub fn status(host: &dyn Host) -> DiskIndexStatus {
    let snapshot = lock(&HEALTH).clone();
    let vols = lock(&VOLUMES);
    let volume = |mount_point: String, state: &str, error: Option<String>| VolumeStatus {
        mount_point,
        state: state.into(),
        entries: 0,
        crawl_ms: 0,
        resumed_from_snapshot: false,
        full_disk_access: false,
        partial: true,
        unreadable_dirs: 0,
        error,
        health: None,
    };
    let volumes = vols
        .iter()
        .map(|v| {
            let mount_point = v.mount.to_string_lossy().into_owned();
            let mut status = match (&v.state, &v.info) {
                (State::Ready(_), Some(info)) => info.clone(),
                (State::Failed(error), _) => volume(mount_point, "failed", Some(error.clone())),
                _ => volume(mount_point, "building", None),
            };
            status.health = snapshot
                .as_ref()
                .and_then(|s| {
                    s.volumes
                        .iter()
                        .find(|(mount, _)| *mount == status.mount_point)
                })
                .map(|(_, health)| health.clone());
            status
        })
        .collect();
    let total = vols.len();
    let mut ready = 0usize;
    let mut building: Option<(String, u64)> = None;
    let mut failure: Option<String> = None;
    for vol in vols.iter() {
        match &vol.state {
            State::Ready(_) => ready += 1,
            State::Building => {
                building.get_or_insert_with(|| {
                    let seconds = vol.started.map_or(0, |s| s.elapsed().as_secs());
                    (vol.mount.to_string_lossy().into_owned(), seconds)
                });
            }
            State::Failed(error) => {
                failure.get_or_insert_with(|| error.clone());
            }
        }
    }
    drop(vols);
    let mode = current_mode();
    let last_failure = lock(&LAST_FAILURE).clone();
    let (name, note) = match &mode {
        Mode::Running => running_state(
            total,
            ready,
            building.as_ref(),
            failure.as_deref(),
            last_failure.as_deref(),
        ),
        other => (
            mode_name(other),
            mode_reasons(host, other).into_iter().next(),
        ),
    };
    let resume_at = match &mode {
        Mode::Paused { until, .. } => Some(*until),
        _ => None,
    };
    let details = snapshot
        .as_ref()
        .map(|s| s.details.clone())
        .unwrap_or_default();
    DiskIndexStatus {
        supported: true,
        volumes,
        health: snapshot.map(|s| s.overall),
        mode: name.into(),
        resume_at,
        note,
        details,
        scope: if matches!(mode, Mode::Disabled) {
            String::new()
        } else {
            lock(&SCOPE_LABEL).clone()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_ladder_reads_back_and_a_bad_file_is_a_new_one() {
        let ladder = Ladder {
            trips: 2,
            paused_until: Some(900),
            pause_minutes: 10,
            auto_off: false,
            reason: "crawl repeating on /".into(),
        };
        let bytes = serde_json::to_vec(&ladder_body(&ladder)).unwrap();
        let back = ladder_from(Some(bytes));
        assert_eq!(back.trips, 2);
        assert_eq!(back.paused_until, Some(900));
        assert_eq!(back.pause_minutes, 10);
        assert_eq!(back.reason, ladder.reason);
        assert_eq!(ladder_from(Some(b"{".to_vec())).trips, 0);
        assert_eq!(ladder_from(None).trips, 0);
    }
}
