//! The document watcher and the explorer folder watches: `file-changed` for every open
//! file-backed tab and `explorer:changed` for the explorer sidebar's folders.

use std::path::Path;

use tauri::{AppHandle, Emitter, Manager};

use super::path_broker::PathBroker;
use super::DocumentHost;
use crate::{ExplorerWatchState, FileWatchState, WorkspaceWatcher};

/// The workspace's watcher seam over a running app.
pub struct AppWatcher<'a>(pub &'a AppHandle);

impl WorkspaceWatcher for AppWatcher<'_> {
    fn watch_files(&self, paths: &[String]) -> Result<(), String> {
        watch_many(self.0, self.0.state::<FileWatchState>().inner(), paths)
    }
    fn clear_files(&self) {
        self.0.state::<FileWatchState>().inner().clear();
    }
    fn watch_dir(&self, canon_dir: &Path, display_dir: &str) -> Result<(), String> {
        watch_explorer_dir(
            self.0,
            self.0.state::<ExplorerWatchState>().inner(),
            canon_dir,
            display_dir,
        )
    }
    fn unwatch_dirs(&self, keys: &[String]) {
        self.0.state::<ExplorerWatchState>().inner().unwatch(keys);
    }
}

/// Watch the open files, replacing the previous watch. `file-changed` carries the path string the
/// renderer passed, and is sent only while the `PathBroker` still grants that file.
pub fn watch_many(app: &AppHandle, state: &FileWatchState, paths: &[String]) -> Result<(), String> {
    let grants = {
        let app = app.clone();
        // Look the broker up fresh on every check so a revocation after arming is honoured.
        move |canonical: &Path| {
            app.try_state::<PathBroker>()
                .map(|broker| broker.is_granted_normalized(canonical).unwrap_or(false))
                .unwrap_or(false)
        }
    };
    let emitter = app.clone();
    let log = app.state::<DocumentHost>().log;
    state.watch_many(paths, grants, move |path| {
        log.note_failure("file_changed_not_sent", emitter.emit("file-changed", path));
    })
}

/// Watch a sidebar folder; `explorer:changed` carries `{"dir": display_dir}`.
pub fn watch_explorer_dir(
    app: &AppHandle,
    state: &ExplorerWatchState,
    canon_dir: &Path,
    display_dir: &str,
) -> Result<(), String> {
    let app = app.clone();
    let log = app.state::<DocumentHost>().log;
    state.watch(canon_dir, display_dir, move |dir| {
        log.note_failure(
            "explorer_changed_not_sent",
            app.emit("explorer:changed", serde_json::json!({ "dir": dir })),
        );
    })
}
