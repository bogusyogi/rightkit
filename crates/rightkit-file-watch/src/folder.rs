//! A watch on one folder that outlives the folder, and a debouncer for the signals it raises. The
//! host passes the thread names, the intervals and what to run.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{TypedOptions, TypedWatcher, WatchError, WatchEvent};

const POLL: Duration = Duration::from_secs(1);
const RETRY_STEP: Duration = Duration::from_secs(2);

/// Runs `run` once the returned sender has been quiet for `quiet`, or at the first signal after
/// `max_hold` of continuous ones. The thread ends when every sender is dropped.
pub fn debounce(
    name: &str,
    quiet: Duration,
    max_hold: Duration,
    run: impl Fn() + Send + 'static,
) -> (Sender<()>, io::Result<()>) {
    let (tx, rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            while rx.recv().is_ok() {
                let first = Instant::now();
                loop {
                    match rx.recv_timeout(quiet) {
                        Ok(()) if first.elapsed() < max_hold => {}
                        Ok(()) | Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                run();
            }
        });
    (tx, spawned.map(drop))
}

/// Which changes a folder watch reports.
#[derive(Clone, Copy, Debug)]
pub struct FolderChanges {
    /// Also report entries below the folder's own children.
    pub subtree: bool,
    /// Creations, deletions and renames.
    pub names: bool,
    /// Content and size changes.
    pub writes: bool,
}

/// Stops its folder watch when told to; dropping it leaves the watch running.
pub struct FolderWatch {
    stop: Arc<AtomicBool>,
}

impl FolderWatch {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Watches `dir` on a thread of its own. `on_change` gets the changed paths relative to `dir`,
/// or an empty list after an overflow. While the folder cannot be watched it is tried again every
/// `missing_retry`.
pub fn watch_folder(
    name: &str,
    dir: PathBuf,
    changes: FolderChanges,
    missing_retry: Duration,
    on_change: impl Fn(&[String]) + Send + 'static,
) -> (FolderWatch, io::Result<()>) {
    let control = FolderWatch {
        stop: Arc::new(AtomicBool::new(false)),
    };
    let stop = control.stop.clone();
    let spawned = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                run(&dir, changes, &on_change, &stop);
                let mut waited = Duration::ZERO;
                while waited < missing_retry && !stop.load(Ordering::Relaxed) {
                    rightkit_wait::named("the watched folder to appear").settle(RETRY_STEP);
                    waited += RETRY_STEP;
                }
            }
        });
    (control, spawned.map(drop))
}

fn run(dir: &Path, changes: FolderChanges, on_change: &impl Fn(&[String]), stop: &AtomicBool) {
    let Ok(watcher) = TypedWatcher::watch_with(dir, TypedOptions::new()) else {
        return;
    };
    let root = dir.canonicalize().ok();
    while !stop.load(Ordering::Relaxed) {
        let event = match watcher.recv_timeout(POLL) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let paths = match event {
            WatchEvent::Overflow | WatchEvent::Error(WatchError::Overflow) => {
                on_change(&[]);
                continue;
            }
            WatchEvent::Error(_) => return,
            WatchEvent::Create(path) | WatchEvent::Delete(path) if changes.names => vec![path],
            WatchEvent::Rename { from, to } if changes.names => vec![from, to],
            WatchEvent::Modify(path) if changes.writes => vec![path],
            _ => continue,
        };
        let names: Vec<String> = paths
            .iter()
            .filter_map(|path| relative_name(path, dir, root.as_deref()))
            .filter(|name| changes.subtree || name.components().count() == 1)
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        if !names.is_empty() {
            on_change(&names);
        }
    }
}

fn relative_name(path: &Path, dir: &Path, root: Option<&Path>) -> Option<PathBuf> {
    let relative = path
        .strip_prefix(dir)
        .ok()
        .or_else(|| root.and_then(|root| path.strip_prefix(root).ok()))?;
    Some(relative.to_path_buf())
}
