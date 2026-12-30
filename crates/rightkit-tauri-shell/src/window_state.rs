//! DPI-independent window geometry persistence and restore.
//!
//! Base: host's `window_state` (the most developed donor: logical-pixel storage, v0 -> v1
//! migration, exact-dimension / intersecting / nearest-monitor selection, on-screen title bar
//! clamp, maximised-state memory). Changes: no tokio (debounce on a thread), the state file lives
//! under the shell's per-app directory, and every label is tracked, not only `main`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Monitor, Position, Runtime, Size};

const CURRENT_VERSION: u32 = 1;

/// A store opened on first use, for an app that keeps one in a `static`.
#[derive(Default)]
pub struct LazyWindowStateStore(OnceLock<Arc<WindowStateStore>>);

impl LazyWindowStateStore {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    /// The store, creating the directory `dir` answers on the first successful call.
    pub fn get_or_open(
        &self,
        dir: impl FnOnce() -> Result<PathBuf, String>,
    ) -> Result<Arc<WindowStateStore>, String> {
        if let Some(store) = self.0.get() {
            return Ok(Arc::clone(store));
        }
        let dir = dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("create_dir_all: {e}"))?;
        Ok(Arc::clone(
            self.0.get_or_init(|| Arc::new(WindowStateStore::new(dir))),
        ))
    }
}

/// Restore `label` when it exists. A `hidden` (QA) launch neither shows, focuses nor activates it.
pub fn restore_app_window<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
    activate_after_show: bool,
    hidden: bool,
    store: impl FnOnce() -> Result<Arc<WindowStateStore>, String>,
) -> Result<bool, String> {
    if app.get_webview_window(label).is_none() {
        return Ok(false);
    }
    let activate_after_show = activate_after_show && !hidden;
    // Every restore path asks the visibility guard before it shows the app.
    #[cfg(target_os = "macos")]
    if activate_after_show
        && matches!(
            crate::lifecycle::reveal_mode(app, crate::lifecycle::RevealSource::Restore),
            crate::lifecycle::RevealMode::Foreground
        )
    {
        if let Err(error) = app.show() {
            eprintln!("[window] show failed and was ignored: {error:?}");
        }
    }
    store()?.restore_with(
        app,
        label,
        &RestoreOptions {
            unminimize: activate_after_show,
            show: !hidden,
            focus: activate_after_show,
            restore_minimized: false,
        },
    )
}
const STATE_FILE: &str = "window-state.json";
const DAMAGED_FILE: &str = "window-state.damaged.json";
const MIN_WIDTH: f64 = 600.0;
const MIN_HEIGHT: f64 = 400.0;
pub(crate) const CLAMP_MARGIN_X: f64 = 80.0;
pub(crate) const CLAMP_MARGIN_Y: f64 = 40.0;
const SAVE_DEBOUNCE_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    /// The work area (the monitor less the taskbar, Dock and menu bar), logical pixels. A window
    /// clamps against this rectangle, so it never opens docked to or under the bar. Defaults to the
    /// full monitor when absent (an older snapshot).
    #[serde(default)]
    pub work_x: f64,
    #[serde(default)]
    pub work_y: f64,
    #[serde(default)]
    pub work_width: f64,
    #[serde(default)]
    pub work_height: f64,
}

impl MonitorSnapshot {
    pub(crate) fn from_monitor(m: &Monitor) -> Self {
        let scale = m.scale_factor();
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let work = m.work_area();
        let snapshot = Self {
            x: f64::from(m.position().x) / scale,
            y: f64::from(m.position().y) / scale,
            width: f64::from(m.size().width) / scale,
            height: f64::from(m.size().height) / scale,
            scale,
            work_x: f64::from(work.position.x) / scale,
            work_y: f64::from(work.position.y) / scale,
            work_width: f64::from(work.size.width) / scale,
            work_height: f64::from(work.size.height) / scale,
        };
        snapshot.with_work_area()
    }
    /// The full monitor stands in for a work area that is absent or empty.
    pub(crate) fn with_work_area(mut self) -> Self {
        if self.work_width <= 0.0 || self.work_height <= 0.0 {
            self.work_x = self.x;
            self.work_y = self.y;
            self.work_width = self.width;
            self.work_height = self.height;
        }
        self
    }
    fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
    /// The window was minimised when last saved. Its `x`, `y`, `width` and `height` are the last
    /// normal geometry, never the off-screen rectangle a minimised window reports.
    #[serde(default)]
    pub minimized: bool,
    pub monitor: MonitorSnapshot,
    #[serde(default)]
    pub version: u32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct PersistedStore {
    #[serde(flatten)]
    states: HashMap<String, WindowState>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn default_normal(monitor: MonitorSnapshot) -> WindowState {
    let width = 1200.0_f64.min(monitor.width);
    let height = 800.0_f64.min(monitor.height);
    WindowState {
        x: monitor.x + (monitor.width - width).max(0.0) / 2.0,
        y: monitor.y + (monitor.height - height).max(0.0) / 2.0,
        width,
        height,
        maximized: false,
        minimized: false,
        monitor,
        version: CURRENT_VERSION,
    }
}

fn migrate(mut store: PersistedStore) -> PersistedStore {
    for s in store.states.values_mut() {
        if s.version < CURRENT_VERSION {
            let scale = if s.monitor.scale.is_finite() && s.monitor.scale > 0.0 {
                s.monitor.scale
            } else {
                1.0
            };
            s.x /= scale;
            s.y /= scale;
            s.width /= scale;
            s.height /= scale;
            s.version = CURRENT_VERSION;
        }
    }
    store
}

enum LoadError {
    Read(String),
    Parse(String),
}

/// The saved store. A missing or empty file is an empty store; a file that cannot be read or parsed
/// is an error.
fn load_store(dir: &Path) -> Result<PersistedStore, LoadError> {
    match std::fs::read_to_string(dir.join(STATE_FILE)) {
        Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .map(migrate)
            .map_err(|e| LoadError::Parse(format!("parse {STATE_FILE}: {e}"))),
        Ok(_) => Ok(PersistedStore::default()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PersistedStore::default()),
        Err(err) => Err(LoadError::Read(format!("read {STATE_FILE}: {err}"))),
    }
}

/// The store a save changes. A file that cannot be read stops the save, so the geometry of the other
/// windows is not replaced; one that does not parse is set aside whole, so saving works again.
fn load_store_to_change(dir: &Path) -> Result<PersistedStore, String> {
    match load_store(dir) {
        Ok(store) => Ok(store),
        Err(LoadError::Read(error)) => Err(error),
        Err(LoadError::Parse(error)) => {
            std::fs::rename(dir.join(STATE_FILE), dir.join(DAMAGED_FILE))
                .map_err(|e| format!("{error}; set aside: {e}"))?;
            eprintln!("[window] {error}; the file was set aside as {DAMAGED_FILE}");
            Ok(PersistedStore::default())
        }
    }
}

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

fn save_store(dir: &Path, store: &PersistedStore) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let body = serde_json::to_string_pretty(store).map_err(|e| format!("serialize: {e}"))?;
    // Unique staging per publication: concurrent writers never share (or rename away) one
    // fixed temp file, and the rename is the only step that touches the live file.
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{STATE_FILE}.tmp.{}-{seq}", std::process::id()));
    std::fs::write(&tmp, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dir.join(STATE_FILE))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .map_err(|e| format!("rename state: {e}"))
}

fn distance(ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    (ax - bx).powi(2) + (ay - by).powi(2)
}
fn distance_to_center(m: &MonitorSnapshot, p: (f64, f64)) -> f64 {
    distance(m.center().0, m.center().1, p.0, p.1)
}

/// Pure geometry projection: where should a saved window land on the current monitors? The size is
/// no larger than the target monitor's work area. The position keeps the top edge inside it and a
/// strip of the window reachable; a window saved low or half off the side stays there (#1022).
pub fn restoreable_state(state: &WindowState, monitors: &[MonitorSnapshot]) -> LogicalRect {
    let saved_monitor = state.monitor;
    let w = LogicalRect {
        x: state.x,
        y: state.y,
        width: state.width,
        height: state.height,
    };
    // With no display to project onto, the saved rectangle is the only answer.
    if monitors.is_empty() {
        return w;
    }
    let exact = monitors
        .iter()
        .filter(|m| {
            (m.width - saved_monitor.width).abs() < 0.5
                && (m.height - saved_monitor.height).abs() < 0.5
        })
        .min_by(|a, b| {
            distance(a.x, a.y, saved_monitor.x, saved_monitor.y).total_cmp(&distance(
                b.x,
                b.y,
                saved_monitor.x,
                saved_monitor.y,
            ))
        });
    let center = (w.x + w.width / 2.0, w.y + w.height / 2.0);
    let intersecting = monitors
        .iter()
        .filter(|m| {
            w.x < m.x + m.width
                && w.x + w.width > m.x
                && w.y < m.y + m.height
                && w.y + w.height > m.y
        })
        .min_by(|a, b| distance_to_center(a, center).total_cmp(&distance_to_center(b, center)));
    let target = exact.or(intersecting).copied().unwrap_or_else(|| {
        *monitors
            .iter()
            .min_by(|a, b| {
                distance_to_center(a, saved_monitor.center())
                    .total_cmp(&distance_to_center(b, saved_monitor.center()))
            })
            .expect("non-empty monitors")
    });
    let target = target.with_work_area();
    let mut x = w.x + target.x - saved_monitor.x;
    let mut y = w.y + target.y - saved_monitor.y;
    let (wx, wy, ww, wh) = (
        target.work_x,
        target.work_y,
        target.work_width,
        target.work_height,
    );
    let width = w.width.min(ww).max(MIN_WIDTH.min(ww));
    let height = w.height.min(wh).max(MIN_HEIGHT.min(wh));
    let max_x = wx + ww - CLAMP_MARGIN_X;
    let max_y = wy + wh - CLAMP_MARGIN_Y;
    let min_x = wx - (width - CLAMP_MARGIN_X).max(0.0);
    x = if min_x <= max_x {
        x.clamp(min_x, max_x)
    } else {
        wx
    };
    y = if wy <= max_y { y.clamp(wy, max_y) } else { wy };
    LogicalRect {
        x,
        y,
        width,
        height,
    }
}

/// Logical size of the window's frame: its outer size less its inner size.
pub(crate) fn frame_size<R: Runtime>(
    window: &tauri::WebviewWindow<R>,
) -> Result<(f64, f64), String> {
    let scale = window.scale_factor().map_err(|e| format!("scale: {e}"))?;
    let outer = window
        .outer_size()
        .map_err(|e| format!("outer_size: {e}"))?;
    let inner = window
        .inner_size()
        .map_err(|e| format!("inner_size: {e}"))?;
    Ok((
        f64::from(outer.width.saturating_sub(inner.width)) / scale,
        f64::from(outer.height.saturating_sub(inner.height)) / scale,
    ))
}

/// Result of [`WindowStateStore::import_legacy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyImport {
    /// The legacy file was read; `entries` were added (0 when every label already existed).
    Imported { entries: usize },
    /// An earlier call already imported this source.
    AlreadyImported,
    /// No legacy file exists (nothing marked; a later call may still import).
    NoLegacyFile,
}

/// Per-app store with debounced saves.
pub struct WindowStateStore {
    dir: PathBuf,
    generations: Mutex<HashMap<String, Arc<AtomicU64>>>,
    /// Serialises every load -> modify -> publish cycle. Without it two saves (a debounced
    /// thread and an exit save, or two labels) can each load, insert only their own entry and
    /// publish, silently dropping the other's; an older scheduled save can also win the rename.
    io: Mutex<()>,
    /// Labels whose geometry is a passing one (mini mode) and is not saved.
    held: Mutex<HashSet<String>>,
    /// Label prefixes of windows whose geometry is never saved or restored.
    skipped: Vec<String>,
    /// The debounced save pending per label: one waiting thread per label, restarted by each event.
    debounce: Mutex<HashMap<String, Debounce>>,
}

/// A debounced save waiting for its window to go quiet.
struct Debounce {
    last: Instant,
    token: u64,
}

impl WindowStateStore {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            generations: Mutex::new(HashMap::new()),
            io: Mutex::new(()),
            held: Mutex::default(),
            debounce: Mutex::new(HashMap::new()),
            skipped: Vec::new(),
        }
    }
    fn io_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.io.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Never save or restore a window whose label starts with one of `prefixes`: windows numbered afresh in each run,
    /// sign-in popups above all, where a saved place belongs to some other window. Entries already saved for them are
    /// not read and leave the file at the next save.
    pub fn skipping(mut self, prefixes: Vec<String>) -> Self {
        self.skipped = prefixes;
        self
    }

    fn skips(&self, label: &str) -> bool {
        self.skipped.iter().any(|prefix| label.starts_with(prefix))
    }

    /// The saved store as a save changes it: without the windows that are skipped.
    fn store_to_change(&self) -> Result<PersistedStore, String> {
        let mut store = load_store_to_change(&self.dir)?;
        store.states.retain(|label, _| !self.skips(label));
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stop saving `label`'s geometry until [`Self::release`]; what was saved before stays.
    pub fn hold(&self, label: &str) {
        self.held().insert(label.to_owned());
    }

    pub fn release(&self, label: &str) {
        self.held().remove(label);
    }
    fn generation(&self, label: &str) -> Arc<AtomicU64> {
        Arc::clone(
            self.generations
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(label.to_owned())
                .or_default(),
        )
    }

    /// The state saved for `label`, if any. Reads the file; applies nothing to any window.
    pub fn saved(&self, label: &str) -> Option<WindowState> {
        let _io = self.io_lock();
        if self.skips(label) {
            return None;
        }
        load_store(&self.dir).ok()?.states.remove(label)
    }

    /// Import a legacy per-app geometry store once (M1-G5; host `window_state/mod.rs:92,110-118`
    /// shape: a flat `label -> state` JSON object, `version` 0 meaning physical pixels).
    ///
    /// Each legacy entry runs through the same v0 -> v1 migration the store applies on load, then is
    /// added under its owner label (`label_map` is `(legacy, owner)` pairs; an empty map keeps every
    /// label). An owner entry that already exists is never overwritten. Idempotent: a marker file
    /// `window-state.imported-<source_id>` is written after the first attempt that found the legacy
    /// file (a missing file is not marked, so a later-appearing file still imports), and later
    /// calls return [`LegacyImport::AlreadyImported`]. The legacy file is left in place. A legacy
    /// file that does not parse is reported as an error and not marked.
    pub fn import_legacy(
        &self,
        source_id: &str,
        legacy_file: &Path,
        label_map: &[(&str, &str)],
    ) -> Result<LegacyImport, String> {
        if source_id.is_empty()
            || !source_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err("invalid import source id".into());
        }
        let marker = self.dir.join(format!("window-state.imported-{source_id}"));
        if marker.exists() {
            return Ok(LegacyImport::AlreadyImported);
        }
        let raw = match std::fs::read_to_string(legacy_file) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LegacyImport::NoLegacyFile);
            }
            Err(e) => return Err(format!("read {}: {e}", legacy_file.display())),
        };
        // Marker check, RMW and marker publication are one cycle: a concurrent save between
        // the load and the publish would otherwise be overwritten by the imported snapshot.
        let _io = self.io_lock();
        if marker.exists() {
            return Ok(LegacyImport::AlreadyImported);
        }
        let legacy: PersistedStore = if raw.trim().is_empty() {
            PersistedStore::default()
        } else {
            serde_json::from_str(&raw)
                .map(migrate)
                .map_err(|e| format!("parse {}: {e}", legacy_file.display()))?
        };
        let mut store = load_store_to_change(&self.dir)?;
        let mut imported = 0;
        for (label, state) in legacy.states {
            let target = if label_map.is_empty() {
                label
            } else {
                match label_map.iter().find(|(from, _)| *from == label) {
                    Some((_, to)) => (*to).to_owned(),
                    None => continue,
                }
            };
            if store.states.contains_key(&target) {
                continue;
            }
            store.states.insert(target, state);
            imported += 1;
        }
        if imported > 0 {
            save_store(&self.dir, &store)?;
        }
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("create {}: {e}", self.dir.display()))?;
        std::fs::write(&marker, b"1").map_err(|e| format!("write {}: {e}", marker.display()))?;
        Ok(LegacyImport::Imported { entries: imported })
    }

    /// Record `state` for `label` without touching a window (a host that tracks its own geometry,
    /// or a test).
    pub fn save_state(&self, label: &str, state: WindowState) -> Result<(), String> {
        if self.skips(label) {
            return Ok(());
        }
        let _io = self.io_lock();
        let mut store = self.store_to_change()?;
        store.states.insert(label.to_owned(), state);
        save_store(&self.dir, &store)
    }

    /// Apply saved geometry to `label` (hidden or not). Returns whether a saved state existed.
    /// Positions only; equal to [`WindowStateStore::restore_with`] with the default options.
    pub fn restore<R: Runtime>(&self, app: &AppHandle<R>, label: &str) -> Result<bool, String> {
        self.restore_with(app, label, &RestoreOptions::default())
    }

    /// [`WindowStateStore::restore`] that can also bring the window up: `options` may unminimise,
    /// show and focus it, and re-minimise a window saved minimised. The visibility options apply
    /// whenever the window exists, saved geometry or not (a first run still shows). Returns whether
    /// saved geometry was applied. Nothing calls this for you outside the full `Shell` plugin.
    pub fn restore_with<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        label: &str,
        options: &RestoreOptions,
    ) -> Result<bool, String> {
        let Some(window) = app.get_webview_window(label) else {
            return Ok(false);
        };
        // The visibility guard has the last word on unminimise, show and focus.
        let constrained = options.constrained(crate::lifecycle::reveal_mode(
            app,
            crate::lifecycle::RevealSource::Restore,
        ));
        let options = &constrained;
        let monitors = window
            .available_monitors()
            .map_err(|e| format!("available_monitors: {e}"))?;
        // The saved size is the inner one; the frame has to fit in the work area with it.
        let (frame_width, frame_height) = frame_size(&window)?;
        let snapshots: Vec<_> = monitors
            .iter()
            .map(|monitor| {
                let mut snapshot = MonitorSnapshot::from_monitor(monitor);
                snapshot.work_width = (snapshot.work_width - frame_width).max(1.0);
                snapshot.work_height = (snapshot.work_height - frame_height).max(1.0);
                snapshot
            })
            .collect();
        let state = self.saved(label).filter(|_| !snapshots.is_empty());
        let mut target = WindowTarget(&window);
        match state {
            Some(mut state) => {
                state.maximized &=
                    crate::lifecycle::may_change_state(app, window.is_visible().unwrap_or(false));
                let rect = restoreable_state(&state, &snapshots);
                apply_restore(&mut target, rect, &state, options);
                Ok(true)
            }
            None => {
                apply_visibility(&mut target, options, false);
                Ok(false)
            }
        }
    }

    pub fn schedule_save<R: Runtime>(self: &Arc<Self>, app: AppHandle<R>, label: String) {
        let token = self.begin_save(&label);
        let spawn = {
            let mut pending = self.debounce_lock();
            let waiting = pending.contains_key(&label);
            pending.insert(
                label.clone(),
                Debounce {
                    last: Instant::now(),
                    token,
                },
            );
            !waiting
        };
        if spawn {
            let this = Arc::clone(self);
            std::thread::spawn(move || this.debounced_save(app, label));
        }
    }

    /// Waits until `label` has been quiet for the debounce window, then saves it once, unless a
    /// newer save superseded the last scheduled one.
    fn debounced_save<R: Runtime>(&self, app: AppHandle<R>, label: String) {
        let window = Duration::from_millis(SAVE_DEBOUNCE_MS);
        loop {
            let entry = {
                let mut pending = self.debounce_lock();
                let quiet = pending
                    .get(&label)
                    .map(|entry| entry.last.elapsed() >= window);
                match quiet {
                    None => return,
                    Some(false) => None,
                    Some(true) => pending.remove(&label),
                }
            };
            match entry {
                Some(entry) => {
                    if self.generation(&label).load(Ordering::SeqCst) == entry.token {
                        let _ = self.save_generation(&app, &label, entry.token);
                    }
                    return;
                }
                None => {
                    let last = self.debounce_lock().get(&label).map(|entry| entry.last);
                    let Some(last) = last else { return };
                    std::thread::sleep(window.saturating_sub(last.elapsed()));
                }
            }
        }
    }

    fn debounce_lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Debounce>> {
        self.debounce.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Token allocation and publication share one lock: a newer invocation invalidates all
    // older snapshots, including an in-flight debounced save and immediate exit saves.
    fn begin_save(&self, label: &str) -> u64 {
        let _io = self.io_lock();
        self.generation(label).fetch_add(1, Ordering::SeqCst) + 1
    }

    /// [`Self::save_now`], reporting a failure instead of returning it.
    pub fn save_now_or_warn<R: Runtime>(&self, app: &AppHandle<R>, label: &str) {
        if let Err(error) = self.save_now(app, label) {
            eprintln!("[window] save_now failed and was ignored: {error:?}");
        }
    }

    pub fn save_now<R: Runtime>(&self, app: &AppHandle<R>, label: &str) -> Result<(), String> {
        self.save_generation(app, label, self.begin_save(label))
    }

    fn save_generation<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        label: &str,
        token: u64,
    ) -> Result<(), String> {
        let Some(window) = crate::shell_window::shell_window(app, label) else {
            return Ok(());
        };
        if window.is_fullscreen().unwrap_or(false) {
            return Ok(());
        }
        let minimized = window.is_minimized().unwrap_or(false);
        let scale = window.scale_factor().map_err(|e| format!("scale: {e}"))?;
        let Some(monitor) = window
            .current_monitor()
            .map_err(|e| format!("current_monitor: {e}"))?
        else {
            return Ok(());
        };
        let monitor = MonitorSnapshot::from_monitor(&monitor);
        let maximized = window.is_maximized().unwrap_or(false);
        // A minimised window reports an off-screen rectangle on some platforms: never read it.
        let geometry = if maximized || minimized {
            None
        } else {
            let p = window
                .outer_position()
                .map_err(|e| format!("outer_position: {e}"))?;
            let s = window
                .inner_size()
                .map_err(|e| format!("inner_size: {e}"))?;
            Some((
                f64::from(p.x) / scale,
                f64::from(p.y) / scale,
                f64::from(s.width) / scale,
                f64::from(s.height) / scale,
            ))
        };
        self.publish_generation(label, token, monitor, maximized, minimized, geometry)
    }

    fn publish_generation(
        &self,
        label: &str,
        token: u64,
        monitor: MonitorSnapshot,
        maximized: bool,
        minimized: bool,
        geometry: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), String> {
        let _io = self.io_lock();
        if self.generation(label).load(Ordering::SeqCst) != token
            || self.held().contains(label)
            || self.skips(label)
        {
            return Ok(());
        }
        let mut store = self.store_to_change()?;
        let state = next_state(
            store.states.get(label),
            monitor,
            maximized,
            minimized,
            geometry,
        );
        store.states.insert(label.to_owned(), state);
        save_store(&self.dir, &store)
    }
}

/// The state to save next. `geometry` is the live `(x, y, width, height)` in logical pixels and is
/// only read for a window that is neither maximised nor minimised; otherwise the last normal
/// geometry is kept (or the default rectangle when none was saved).
pub fn next_state(
    prev: Option<&WindowState>,
    monitor: MonitorSnapshot,
    maximized: bool,
    minimized: bool,
    geometry: Option<(f64, f64, f64, f64)>,
) -> WindowState {
    match (maximized || minimized, geometry) {
        (false, Some((x, y, width, height))) => WindowState {
            x,
            y,
            width,
            height,
            maximized: false,
            minimized: false,
            monitor,
            version: CURRENT_VERSION,
        },
        _ => {
            let normal = prev.cloned().unwrap_or_else(|| default_normal(monitor));
            WindowState {
                // A minimised window may report either; keep what was saved if it was maximised.
                maximized: maximized || (minimized && normal.maximized),
                minimized,
                monitor,
                version: CURRENT_VERSION,
                ..normal
            }
        }
    }
}

/// What [`WindowStateStore::restore_with`] does besides positioning. The default does nothing else,
/// which is what `restore` and the full plugin have always done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RestoreOptions {
    /// Unminimise the window.
    pub unminimize: bool,
    /// Show the window.
    pub show: bool,
    /// Give the window focus (raises it; leave off for a window that must not steal focus).
    pub focus: bool,
    /// Minimise again a window that was saved minimised. Applied last, after `show`.
    pub restore_minimized: bool,
}

impl RestoreOptions {
    /// These options as the visibility guard allows them: `Forbidden` strips unminimise, show,
    /// focus and re-minimise; `Background` strips unminimise and focus (QA never raises a window).
    pub fn constrained(self, mode: crate::lifecycle::RevealMode) -> Self {
        use crate::lifecycle::RevealMode;
        match mode {
            RevealMode::Foreground => self,
            RevealMode::Background => Self {
                unminimize: false,
                focus: false,
                ..self
            },
            RevealMode::Forbidden => Self {
                unminimize: false,
                show: false,
                focus: false,
                restore_minimized: false,
            },
        }
    }
}

/// The window calls a restore makes, so the order is testable without a window.
pub trait RestoreTarget {
    fn unmaximize(&mut self);
    fn set_size(&mut self, width: f64, height: f64);
    fn set_position(&mut self, x: f64, y: f64);
    fn maximize(&mut self);
    fn unminimize(&mut self);
    fn show(&mut self);
    fn focus(&mut self);
    fn minimize(&mut self);
}

struct WindowTarget<'a, R: Runtime>(&'a tauri::WebviewWindow<R>);

impl<R: Runtime> RestoreTarget for WindowTarget<'_, R> {
    fn unmaximize(&mut self) {
        let _ = self.0.unmaximize();
    }
    fn set_size(&mut self, width: f64, height: f64) {
        let _ = self
            .0
            .set_size(Size::Logical(LogicalSize { width, height }));
    }
    fn set_position(&mut self, x: f64, y: f64) {
        let _ = self
            .0
            .set_position(Position::Logical(LogicalPosition { x, y }));
    }
    fn maximize(&mut self) {
        let _ = self.0.maximize();
    }
    fn unminimize(&mut self) {
        let _ = self.0.unminimize();
    }
    fn show(&mut self) {
        let _ = self.0.show();
    }
    fn focus(&mut self) {
        let _ = self.0.set_focus();
    }
    fn minimize(&mut self) {
        let _ = self.0.minimize();
    }
}

/// Geometry first (size and position, then maximised), then the requested visibility.
pub fn apply_restore<T: RestoreTarget>(
    target: &mut T,
    rect: LogicalRect,
    state: &WindowState,
    options: &RestoreOptions,
) {
    target.unmaximize();
    target.set_size(rect.width, rect.height);
    target.set_position(rect.x, rect.y);
    if state.maximized {
        target.maximize();
    }
    apply_visibility(target, options, state.minimized);
}

fn apply_visibility<T: RestoreTarget>(
    target: &mut T,
    options: &RestoreOptions,
    was_minimized: bool,
) {
    if options.unminimize {
        target.unminimize();
    }
    if options.show {
        target.show();
    }
    if options.focus {
        target.focus();
    }
    if options.restore_minimized && was_minimized {
        target.minimize();
    }
}

#[cfg(test)]
mod publication_order_tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn a_skipped_window_is_neither_read_nor_kept() {
        let dir = tempfile::tempdir().unwrap();
        let state = saved(false);
        let before = WindowStateStore::new(dir.path().to_owned());
        before.save_state("main", state.clone()).unwrap();
        before.save_state("popup-0", state.clone()).unwrap();

        let store = WindowStateStore::new(dir.path().to_owned()).skipping(vec!["popup-".into()]);
        assert!(store.saved("popup-0").is_none());
        assert!(store.saved("main").is_some());
        store.save_state("popup-1", state.clone()).unwrap();
        store.save_state("main", state).unwrap();

        let file = WindowStateStore::new(dir.path().to_owned());
        assert!(
            file.saved("popup-0").is_none(),
            "the earlier entry left the file"
        );
        assert!(
            file.saved("popup-1").is_none(),
            "a skipped window is not saved"
        );
        assert!(file.saved("main").is_some());
    }

    // rk-test: pure
    #[test]
    fn a_held_window_keeps_what_was_saved_before() {
        let dir = tempfile::tempdir().unwrap();
        let store = WindowStateStore::new(dir.path().to_owned());
        let publish = |x: f64| {
            let token = store.begin_save("main");
            let monitor = MonitorSnapshot {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
                scale: 1.0,
                work_x: 0.0,
                work_y: 0.0,
                work_width: 1920.0,
                work_height: 1080.0,
            };
            let geometry = Some((x, 2.0, 300.0, 400.0));
            store
                .publish_generation("main", token, monitor, false, false, geometry)
                .unwrap();
        };
        publish(1.0);
        store.hold("main");
        publish(50.0);
        assert_eq!(store.saved("main").unwrap().x, 1.0);
        store.release("main");
        publish(70.0);
        assert_eq!(store.saved("main").unwrap().x, 70.0);
    }

    #[test]
    fn newer_immediate_save_invalidates_paused_same_label_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(WindowStateStore::new(dir.path().to_owned()));
        let (captured_tx, captured_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let old_store = Arc::clone(&store);
        let old = std::thread::spawn(move || {
            let token = old_store.begin_save("main");
            let monitor = MonitorSnapshot {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
                scale: 1.0,
                work_x: 0.0,
                work_y: 0.0,
                work_width: 1920.0,
                work_height: 1080.0,
            };
            captured_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            old_store
                .publish_generation(
                    "main",
                    token,
                    monitor,
                    false,
                    false,
                    Some((1.0, 2.0, 300.0, 400.0)),
                )
                .unwrap();
        });
        captured_rx.recv().unwrap();
        let token = store.begin_save("main");
        store
            .publish_generation(
                "main",
                token,
                MonitorSnapshot {
                    x: 0.0,
                    y: 0.0,
                    width: 1920.0,
                    height: 1080.0,
                    scale: 1.0,
                    work_x: 0.0,
                    work_y: 0.0,
                    work_width: 1920.0,
                    work_height: 1080.0,
                },
                false,
                false,
                Some((20.0, 30.0, 600.0, 700.0)),
            )
            .unwrap();
        resume_tx.send(()).unwrap();
        old.join().unwrap();
        let state = store.saved("main").unwrap();
        assert_eq!(
            (state.x, state.y, state.width, state.height),
            (20.0, 30.0, 600.0, 700.0)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn monitor() -> MonitorSnapshot {
        MonitorSnapshot {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
            scale: 1.0,
            work_x: 0.0,
            work_y: 0.0,
            work_width: 1920.0,
            work_height: 1080.0,
        }
    }

    fn saved(minimized: bool) -> WindowState {
        WindowState {
            x: 100.0,
            y: 80.0,
            width: 1000.0,
            height: 700.0,
            maximized: false,
            minimized,
            monitor: monitor(),
            version: 1,
        }
    }

    #[test]
    fn a_minimised_window_is_saved_without_losing_its_normal_geometry() {
        let prev = saved(false);
        let next = next_state(Some(&prev), monitor(), false, true, None);
        assert!(next.minimized);
        assert_eq!(
            (next.x, next.y, next.width, next.height),
            (100.0, 80.0, 1000.0, 700.0)
        );

        // Un-minimised again: live geometry wins and the flag clears.
        let live = Some((5.0, 6.0, 800.0, 500.0));
        let back = next_state(Some(&next), monitor(), false, false, live);
        assert!(!back.minimized);
        assert_eq!(
            (back.x, back.y, back.width, back.height),
            (5.0, 6.0, 800.0, 500.0)
        );

        // Minimised with nothing saved yet falls back to the default normal rectangle.
        let first = next_state(None, monitor(), false, true, None);
        assert!(first.minimized && first.width > 0.0);
    }

    #[test]
    fn old_state_files_without_the_flag_still_load() {
        let raw = r#"{"x":1.0,"y":2.0,"width":900.0,"height":600.0,"maximized":false,
            "monitor":{"x":0.0,"y":0.0,"width":1920.0,"height":1080.0,"scale":1.0},"version":1}"#;
        let s: WindowState = serde_json::from_str(raw).unwrap();
        assert!(!s.minimized);
    }

    #[test]
    fn the_store_works_standalone_with_an_explicit_directory_and_never_restores_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let store = WindowStateStore::new(PathBuf::from(dir.path()));
        assert_eq!(store.dir(), dir.path());
        assert!(store.saved("main").is_none());

        store.save_state("main", saved(true)).unwrap();
        assert_eq!(store.saved("main"), Some(saved(true)));
        assert!(dir.path().join("window-state.json").is_file());

        // A second store over the same directory sees it; nothing here touched a window.
        let again = WindowStateStore::new(dir.path().to_path_buf());
        assert_eq!(again.saved("main"), Some(saved(true)));
    }

    #[test]
    fn a_state_file_that_does_not_parse_is_set_aside_whole() {
        let dir = tempfile::tempdir().unwrap();
        let store = WindowStateStore::new(PathBuf::from(dir.path()));
        let path = dir.path().join("window-state.json");
        std::fs::write(&path, "{ \"states\": ").unwrap();

        store.save_state("other", saved(false)).unwrap();
        let aside = dir.path().join("window-state.damaged.json");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), "{ \"states\": ");
        assert_eq!(store.saved("other"), Some(saved(false)));
    }

    #[test]
    fn concurrent_saves_keep_every_label_and_leave_no_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(WindowStateStore::new(dir.path().to_path_buf()));
        std::thread::scope(|scope| {
            for i in 0..8 {
                let store = store.clone();
                scope.spawn(move || {
                    for round in 0..10 {
                        let mut state = saved(false);
                        state.x = f64::from(i * 100 + round);
                        store.save_state(&format!("w{i}"), state).unwrap();
                    }
                });
            }
        });
        for i in 0..8 {
            let state = store.saved(&format!("w{i}")).expect("label kept");
            assert_eq!(state.x, f64::from(i * 100 + 9), "newest save wins for w{i}");
        }
        // The live file is valid JSON and unique staging files never linger after publication.
        let raw = std::fs::read_to_string(dir.path().join("window-state.json")).unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&raw).is_ok());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert_eq!(leftovers, Vec::<String>::new());
    }

    #[test]
    fn restore_against_a_runtime_with_no_shell_state_is_a_clean_no() {
        let app = tauri::test::mock_app();
        let _w = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = WindowStateStore::new(dir.path().to_path_buf());
        store.save_state("main", saved(false)).unwrap();
        // The mock runtime lists no monitors, so nothing can be positioned: false, not a panic or error.
        assert_eq!(store.restore(app.handle(), "main"), Ok(false));
        let show = RestoreOptions {
            show: true,
            ..Default::default()
        };
        assert_eq!(store.restore_with(app.handle(), "main", &show), Ok(false));
        assert_eq!(store.restore(app.handle(), "absent"), Ok(false));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rk-ws-legacy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const LEGACY_V0: &str = r#"{"main":{"x":200.0,"y":100.0,"width":2400.0,"height":1600.0,"maximized":true,
    "monitor":{"x":0.0,"y":0.0,"width":1440.0,"height":900.0,"scale":2.0}},
    "settings":{"x":10.0,"y":10.0,"width":700.0,"height":500.0,"maximized":false,"version":1,
    "monitor":{"x":0.0,"y":0.0,"width":1440.0,"height":900.0,"scale":2.0}}}"#;

    #[test]
    fn import_legacy_migrates_v0_maps_labels_and_is_idempotent() {
        let dir = tmp("import");
        let legacy = dir.join("legacy.json");
        std::fs::write(&legacy, LEGACY_V0).unwrap();
        let store = WindowStateStore::new(dir.join("shell"));
        let r = store
            .import_legacy("coderight", &legacy, &[("main", "main")])
            .unwrap();
        assert_eq!(r, LegacyImport::Imported { entries: 1 });
        let main = store.saved("main").unwrap();
        // v0 physical pixels divided by the scale; version stamped; unmapped label skipped.
        assert_eq!(
            (main.x, main.y, main.width, main.height),
            (100.0, 50.0, 1200.0, 800.0)
        );
        assert!(main.maximized && !main.minimized);
        assert_eq!(main.version, 1);
        assert!(store.saved("settings").is_none());
        // Second call changes nothing, even if the legacy file changed.
        std::fs::write(&legacy, "{}").unwrap();
        assert_eq!(
            store.import_legacy("coderight", &legacy, &[]).unwrap(),
            LegacyImport::AlreadyImported
        );
        assert_eq!(store.saved("main").unwrap().width, 1200.0);
    }

    #[test]
    fn import_legacy_never_overwrites_and_empty_map_keeps_all_labels() {
        let dir = tmp("keep");
        let legacy = dir.join("legacy.json");
        std::fs::write(&legacy, LEGACY_V0).unwrap();
        let store = WindowStateStore::new(dir.join("shell"));
        store.save_state("main", saved(false)).unwrap();
        let r = store.import_legacy("cr", &legacy, &[]).unwrap();
        assert_eq!(r, LegacyImport::Imported { entries: 1 });
        assert_eq!(store.saved("main").unwrap().width, 1000.0);
        assert_eq!(store.saved("settings").unwrap().width, 700.0);
    }

    #[test]
    fn import_legacy_missing_file_is_not_marked_and_bad_input_errors() {
        let dir = tmp("missing");
        let legacy = dir.join("legacy.json");
        let store = WindowStateStore::new(dir.join("shell"));
        assert_eq!(
            store.import_legacy("cr", &legacy, &[]).unwrap(),
            LegacyImport::NoLegacyFile
        );
        std::fs::write(&legacy, LEGACY_V0).unwrap();
        assert_eq!(
            store.import_legacy("cr", &legacy, &[]).unwrap(),
            LegacyImport::Imported { entries: 2 }
        );
        assert!(store.import_legacy("../x", &legacy, &[]).is_err());
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{not json").unwrap();
        assert!(store.import_legacy("other", &bad, &[]).is_err());
        assert_eq!(
            store
                .import_legacy("other", &dir.join("none.json"), &[])
                .unwrap(),
            LegacyImport::NoLegacyFile
        );
    }
}

#[cfg(test)]
mod reopen_tests {
    use super::*;

    fn monitor(x: f64, y: f64, w: f64, h: f64) -> MonitorSnapshot {
        MonitorSnapshot {
            x,
            y,
            width: w,
            height: h,
            scale: 1.0,
            // The work area is the whole monitor here (no taskbar or menu bar).
            work_x: x,
            work_y: y,
            work_width: w,
            work_height: h,
        }
    }

    fn state(x: f64, y: f64, w: f64, h: f64, on: MonitorSnapshot) -> WindowState {
        WindowState {
            x,
            y,
            width: w,
            height: h,
            maximized: false,
            minimized: false,
            monitor: on,
            version: 1,
        }
    }

    #[test]
    fn windows_reopen_on_screen_after_monitors_change() {
        let laptop = monitor(0.0, 0.0, 1440.0, 900.0);
        let external = monitor(1440.0, 0.0, 2560.0, 1440.0);
        let saved = state(1600.0, 100.0, 1200.0, 800.0, external);

        // Same layout: unchanged.
        let r = restoreable_state(&saved, &[laptop, external]);
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (1600.0, 100.0, 1200.0, 800.0)
        );

        // External display unplugged: the window lands on the laptop, fully reachable.
        let r = restoreable_state(&saved, &[laptop]);
        assert!(
            r.x >= laptop.x - r.width && r.x <= laptop.x + laptop.width - 80.0,
            "{r:?}"
        );
        assert!(r.y >= 0.0 && r.y <= laptop.height - 40.0, "{r:?}");
        assert!(
            r.width <= laptop.width && r.height <= laptop.height,
            "{r:?}"
        );

        // A tiny saved size is raised to the minimum usable size.
        let r = restoreable_state(&state(10.0, 10.0, 100.0, 50.0, laptop), &[laptop]);
        assert_eq!((r.width, r.height), (600.0, 400.0));
    }

    #[test]
    fn restoreable_state_without_monitors_returns_the_saved_rect() {
        let laptop = monitor(0.0, 0.0, 1440.0, 900.0);
        let r = restoreable_state(&state(1600.0, 100.0, 1200.0, 800.0, laptop), &[]);
        assert_eq!(
            (r.x, r.y, r.width, r.height),
            (1600.0, 100.0, 1200.0, 800.0)
        );
    }
}
