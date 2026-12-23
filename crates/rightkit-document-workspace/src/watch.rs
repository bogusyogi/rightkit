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
mod tests {
    use super::*;
    use std::sync::mpsc;

    const WAIT: Duration = Duration::from_secs(10);
    const SILENCE: Duration = Duration::from_millis(800);

    fn temp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        (dir, root)
    }

    #[test]
    fn a_change_is_reported_with_the_callers_spelling() {
        let (_tmp, root) = temp();
        let file = root.join("a.txt");
        std::fs::write(&file, "1").unwrap();
        let shown = file.to_string_lossy().into_owned();
        let state = FileWatchState::default();
        let (tx, rx) = mpsc::channel();
        state
            .watch_many(
                std::slice::from_ref(&shown),
                |_| true,
                move |path| {
                    let _ = tx.send(path.to_string());
                },
            )
            .unwrap();
        std::fs::write(&file, "22").unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), shown);
    }

    #[test]
    fn a_revoked_grant_reports_nothing() {
        let (_tmp, root) = temp();
        let file = root.join("a.txt");
        std::fs::write(&file, "1").unwrap();
        let state = FileWatchState::default();
        let (tx, rx) = mpsc::channel();
        state
            .watch_many(
                &[file.to_string_lossy().into_owned()],
                |_| false,
                move |path| {
                    let _ = tx.send(path.to_string());
                },
            )
            .unwrap();
        std::fs::write(&file, "22").unwrap();
        assert!(rx.recv_timeout(SILENCE).is_err());
    }

    #[test]
    fn no_existing_parent_drops_the_previous_watch_without_an_error() {
        let (_tmp, root) = temp();
        let file = root.join("a.txt");
        std::fs::write(&file, "1").unwrap();
        let state = FileWatchState::default();
        state
            .watch_many(&[file.to_string_lossy().into_owned()], |_| true, |_| {})
            .unwrap();
        assert!(state.0.lock().unwrap().is_some());
        let gone = root.join("missing").join("b.txt");
        state
            .watch_many(&[gone.to_string_lossy().into_owned()], |_| true, |_| {})
            .unwrap();
        assert!(state.0.lock().unwrap().is_none());
    }

    #[test]
    fn a_folder_change_is_reported_until_unwatched() {
        let (_tmp, root) = temp();
        let state = ExplorerWatchState::new();
        let (tx, rx) = mpsc::channel();
        state
            .watch(&root, "shown", move |dir| {
                let _ = tx.send(dir.to_string());
            })
            .unwrap();
        std::fs::write(root.join("new.txt"), "x").unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), "shown");
        state.unwatch(&["unknown".to_string(), path_to_string(&root)]);
        assert!(lock(&state.inner).keys.is_empty());
        assert!(lock(&state.inner).watches.is_empty());
    }

    #[test]
    fn folders_past_the_cap_evict_the_oldest() {
        let (_tmp, root) = temp();
        let state = ExplorerWatchState::new();
        for index in 0..=EXPLORER_WATCH_CAP {
            let dir = root.join(index.to_string());
            std::fs::create_dir(&dir).unwrap();
            state.watch(&dir, "d", |_| {}).unwrap();
        }
        assert_eq!(lock(&state.inner).watches.len(), EXPLORER_WATCH_CAP);
        assert!(!lock(&state.inner).watches.is_watching(&root.join("0")));
    }
}
