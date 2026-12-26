//! The file-watch seam and the watch state behind it. The workspace decides which paths to watch
//! through [`WorkspaceWatcher`]; a host implements it with [`FileWatchState`] and
//! [`ExplorerWatchState`] and keeps only the event channel to its renderer, passed as a callback.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rightkit_file_watch::{
    DirWatchSet, EventFilter, FileChangeKind, FileSetWatcher, WatchEventKind, WatchOptions,
};

use crate::explorer::path_to_string;

/// Trailing quiet period before a changed document is reported.
const FILE_DEBOUNCE: Duration = Duration::from_millis(100);

/// Upper bound on how long a continuous write storm may defer a report. Document watching is
/// trailing-quiet only (one reload after the writes stop), so the cap is far beyond any real save.
const FILE_STORM_CAP: Duration = Duration::from_secs(60 * 60);

/// Quiet period for folder watches: longer than the file one, so that a burst of writes (a build,
/// a checkout) collapses into one report.
const DIR_DEBOUNCE: Duration = Duration::from_millis(200);

/// Most folders watched at once. Past the cap the oldest watch is dropped, never an error: that
/// folder stops live-refreshing until it is watched again.
pub const EXPLORER_WATCH_CAP: usize = 32;

/// Document and folder watching as the host provides it.
pub trait WorkspaceWatcher {
    /// Watch these (already authorized) files, replacing any previous file watch. Emission must
    /// stay gated on the host's live grants.
    fn watch_files(&self, paths: &[String]) -> Result<(), String>;
    /// Drop the file watcher entirely (nothing left to watch).
    fn clear_files(&self);
    /// Watch a canonicalized folder non-recursively; `display_dir` is the string the renderer
    /// passed and what change events must carry back.
    fn watch_dir(&self, canon_dir: &Path, display_dir: &str) -> Result<(), String>;
    /// Stop watching the folders registered under any of these keys. Idempotent.
    fn unwatch_dirs(&self, keys: &[String]);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The single active document watcher. It watches every file of the last [`watch_many`] call
/// (through each file's parent folder, so a rename-over-original save is seen); replacing it drops
/// the previous one.
///
/// [`watch_many`]: FileWatchState::watch_many
#[derive(Default)]
pub struct FileWatchState(pub Mutex<Option<FileSetWatcher>>);

impl FileWatchState {
    /// Watch `paths`, replacing the previous watch. `on_changed` receives each changed file as
    /// the string the caller passed; deletions are not reported. `is_granted` is asked about the
    /// canonical path when an event fires, so a grant revoked after arming stops the report.
    /// Folders that cannot be watched are skipped; when no parent folder exists at all the
    /// previous watch is dropped and nothing is armed.
    pub fn watch_many(
        &self,
        paths: &[String],
        is_granted: impl Fn(&Path) -> bool + Send + Sync + 'static,
        on_changed: impl Fn(&str) + Send + 'static,
    ) -> Result<(), String> {
        let any_parent = paths
            .iter()
            .filter_map(|p| Path::new(p).parent())
            .any(Path::is_dir);
        if !any_parent {
            self.clear();
            return Ok(());
        }

        let targets: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let watcher = FileSetWatcher::watch(
            &targets,
            FILE_DEBOUNCE,
            FILE_STORM_CAP,
            is_granted,
            move |changes| {
                for change in changes {
                    if change.kind == FileChangeKind::Changed {
                        on_changed(&change.path.to_string_lossy());
                    }
                }
            },
        )
        .map_err(|e| e.to_string())?;

        self.replace(Some(watcher));
        Ok(())
    }

    /// Stop watching all files.
    pub fn clear(&self) {
        self.replace(None);
    }

    /// Swap in the new watcher, then drop the previous one outside the lock (dropping joins its
    /// debounce thread). Arming before the swap leaves no gap in which nothing is watching.
    fn replace(&self, next: Option<FileSetWatcher>) {
        let previous = std::mem::replace(&mut *lock(&self.0), next);
        drop(previous);
    }
}

struct ExplorerWatchMap {
    watches: DirWatchSet,
    // Keeps lookup by display string working after a folder is deleted, including Windows paths
    // whose display spelling drops the verbatim prefix and whose parents no longer resolve.
    keys: HashMap<String, PathBuf>,
}

impl Default for ExplorerWatchMap {
    fn default() -> Self {
        let options = WatchOptions {
            filter: EventFilter::new([
                WatchEventKind::Create,
                WatchEventKind::Modify,
                WatchEventKind::Delete,
                WatchEventKind::Rename,
            ]),
            quiet: DIR_DEBOUNCE,
            max_wait: None,
            tolerate_arm_failures: false,
            discard_on_disconnect: true,
            reconcile: false,
            coalesce: true,
        };
        Self {
            watches: DirWatchSet::with_options(EXPLORER_WATCH_CAP, false, options),
            keys: HashMap::new(),
        }
    }
}

/// Non-recursive per-folder watches for a folder tree, independent of [`FileWatchState`]. They
/// only report that a folder's entries changed, never file contents, so they are not gated on
/// grants.
#[derive(Default)]
pub struct ExplorerWatchState {
    inner: Mutex<ExplorerWatchMap>,
}

impl ExplorerWatchState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Watch `canon_dir` (canonicalized by the caller). Each non-empty batch calls `on_changed`
    /// with `display_dir`, the exact string the renderer passed. Idempotent on the canonical
    /// folder; see [`EXPLORER_WATCH_CAP`].
    pub fn watch(
        &self,
        canon_dir: &Path,
        display_dir: &str,
        on_changed: impl Fn(&str) + Send + 'static,
    ) -> Result<(), String> {
        let key = path_to_string(canon_dir);
        let mut guard = lock(&self.inner);
        let dir = display_dir.to_string();
        let result = guard.watches.watch(canon_dir, move |batch| {
            if !batch.is_empty() {
                on_changed(&dir);
            }
        });
        // Pruning and eviction happen before arming, even if registration fails.
        let ExplorerWatchMap { watches, keys } = &mut *guard;
        keys.retain(|_, dir| watches.is_watching(dir));
        result.map_err(|error| error.to_string())?;
        keys.entry(key).or_insert_with(|| canon_dir.to_path_buf());
        keys.entry(display_dir.to_string())
            .or_insert_with(|| canon_dir.to_path_buf());
        Ok(())
    }

    /// Stop watching the folders registered under any of `keys` (the canonical spelling when it
    /// still resolves, plus the raw string). Unknown keys are ignored.
    pub fn unwatch(&self, keys: &[String]) {
        let mut guard = lock(&self.inner);
        for key in keys {
            if let Some(dir) = guard.keys.remove(key) {
                guard.watches.unwatch(&dir);
            }
        }
    }
}

#[cfg(test)]
mod explorer_watch_tests {
    use super::*;

    #[test]
    fn unwatch_by_the_display_string_stops_the_watch() {
        let dir =
            std::env::temp_dir().join(format!("rightkit-explorer-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let canon = dir.canonicalize().unwrap();
        let display = dir.to_string_lossy().to_string();
        let state = ExplorerWatchState::new();
        state.watch(&canon, &display, |_| {}).unwrap();
        state.unwatch(std::slice::from_ref(&display));
        let still_watching = lock(&state.inner).watches.is_watching(&canon);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!still_watching);
    }
}
