//! Small pieces of the background work behind an Apps page: a one-at-a-time flag per job, and the
//! icon queue that returns cached icons at once and renders the rest on a few worker threads.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Locks a mutex, recovering the data when another thread panicked while holding it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Holds a job's busy flag; clears it when dropped, even if the job panics.
pub struct BusyGuard(&'static AtomicBool);

impl BusyGuard {
    /// Takes `flag` for one job. `None` when a job already holds it (the caller does nothing: the
    /// running job reports by event).
    pub fn try_begin(flag: &'static AtomicBool) -> Option<BusyGuard> {
        if flag.swap(true, Ordering::SeqCst) {
            None
        } else {
            Some(BusyGuard(flag))
        }
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The most icon requests handled in one call.
pub const ICON_BATCH: usize = 500;
/// The largest icon PNG sent to a page.
pub const ICON_MAX_BYTES: usize = 512 * 1024;
/// How many icons are rendered at once in the background.
pub const ICON_WORKERS: usize = 2;

/// A cached icon PNG's bytes, when the file reads and is no larger than [`ICON_MAX_BYTES`].
pub fn read_icon_png(png: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(png).ok()?;
    (bytes.len() <= ICON_MAX_BYTES).then_some(bytes)
}

/// The app paths whose icon is being rendered now, so a second request for one does not start a
/// second render.
#[derive(Default)]
pub struct IconQueue {
    pending: Mutex<HashSet<String>>,
}

impl IconQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// From the first [`ICON_BATCH`] of `paths`, the ones `cached` answers `false` for (it is
    /// called once per path, and is where the caller takes a cached icon) and no render is
    /// running for yet; each is now marked as being rendered.
    pub fn claim(&self, paths: Vec<String>, mut cached: impl FnMut(&str) -> bool) -> Vec<String> {
        let missing: Vec<String> = paths
            .into_iter()
            .take(ICON_BATCH)
            .filter(|path| !cached(path))
            .collect();
        let mut set = lock(&self.pending);
        missing
            .into_iter()
            .filter(|path| set.insert(path.clone()))
            .collect()
    }

    /// Renders every claimed path on [`ICON_WORKERS`] threads and waits for them. `render` makes
    /// one icon (`None` when the app has no usable icon); `done` gets the path and the result
    /// after the path is no longer marked as being rendered.
    pub fn render_all<T>(
        &self,
        claimed: Vec<String>,
        render: impl Fn(&str) -> Option<T> + Sync,
        done: impl Fn(String, Option<T>) + Sync,
    ) {
        let queue = Mutex::new(claimed.into_iter());
        std::thread::scope(|scope| {
            for _ in 0..ICON_WORKERS {
                scope.spawn(|| {
                    loop {
                        let next = lock(&queue).next();
                        let Some(path) = next else {
                            break;
                        };
                        let icon = render(&path);
                        lock(&self.pending).remove(&path);
                        done(path, icon);
                    }
                });
            }
        });
    }
}

/// One process's listening ports and open files, on demand only. The identity is checked first,
/// as Quit checks it, so a recycled pid is refused rather than inspected.
pub fn inspect_process(
    pid: u32,
    start_time: u64,
) -> Result<rightkit_system_monitor::process_inspect::ProcessInspection, String> {
    use rightkit_system_monitor::process_inspect::{inspect, live_identity};
    match live_identity(pid) {
        None => Err("That process has already exited.".to_string()),
        Some((current, _)) if current != start_time => {
            Err("That process was replaced by a different one; nothing was inspected.".to_string())
        }
        Some(_) => Ok(inspect(pid)),
    }
}

/// The last path segment without its extension, for a name in a message ("an app" when there is
/// none).
pub fn app_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("an app")
        .to_string()
}

/// Runs `work` on a thread of its own unless a job already holds `busy`; then nothing happens,
/// since the running job reports by event.
pub fn run_exclusive(busy: &'static AtomicBool, work: impl FnOnce() + Send + 'static) {
    let Some(busy) = BusyGuard::try_begin(busy) else {
        return;
    };
    std::thread::spawn(move || {
        let _busy = busy;
        work();
    });
}

/// The last saved app list and when it was saved.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CachedApps<T> {
    pub saved_at: Option<i64>,
    pub apps: Vec<T>,
}

impl<T> CachedApps<T> {
    pub fn of(saved: Option<(i64, Vec<T>)>) -> Self {
        match saved {
            Some((saved_at, apps)) => CachedApps {
                saved_at: Some(saved_at),
                apps,
            },
            None => CachedApps {
                saved_at: None,
                apps: Vec::new(),
            },
        }
    }
}

#[derive(serde::Serialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LeftoversEvent<P> {
    Part { path: String, part: P },
    Done { path: String, error: Option<String> },
}

/// Scans for `path`'s leftovers on a thread, sending each part as `scan` finds it and then how
/// the scan ended.
pub fn stream_leftovers<P: 'static>(
    path: String,
    scan: impl FnOnce(&str, &(dyn Fn(P) + Sync)) -> Result<(), String> + Send + 'static,
    emit: impl Fn(LeftoversEvent<P>) + Send + Sync + 'static,
) {
    std::thread::spawn(move || {
        let result = scan(&path, &|part: P| {
            emit(LeftoversEvent::Part {
                path: path.clone(),
                part,
            });
        });
        emit(LeftoversEvent::Done {
            path: path.clone(),
            error: result.err(),
        });
    });
}

#[derive(serde::Serialize, Clone)]
pub struct IconEvent {
    pub path: String,
    pub data_url: Option<String>,
}

/// The cached icon file as a data URL, under the [`read_icon_png`] size limit.
pub fn icon_file_data_url(png: &Path) -> Option<String> {
    read_icon_png(png).map(|bytes| rightkit_app_icon::png_data_url(&bytes))
}

/// The icons already rendered, by app path; the others are rendered in the background and sent
/// one by one. `render` returns the icon file, rendering it only when asked to.
pub fn icons_now_and_later(
    queue: &'static IconQueue,
    paths: Vec<String>,
    render: fn(&str, bool) -> Option<std::path::PathBuf>,
    emit: impl Fn(IconEvent) + Send + Sync + 'static,
) -> std::collections::HashMap<String, String> {
    let mut ready = std::collections::HashMap::new();
    let pending = queue.claim(paths, |path| {
        match render(path, false).and_then(|png| icon_file_data_url(&png)) {
            Some(url) => {
                ready.insert(path.to_string(), url);
                true
            }
            None => false,
        }
    });
    if !pending.is_empty() {
        std::thread::spawn(move || {
            queue.render_all(
                pending,
                |path| render(path, true).and_then(|png| icon_file_data_url(&png)),
                |path, data_url| emit(IconEvent { path, data_url }),
            );
        });
    }
    ready
}

/// Where one update stands: `running`, `done` or `failed`, with a sentence.
#[derive(serde::Serialize, Clone)]
pub struct UpdateJob {
    pub path: String,
    pub state: &'static str,
    pub message: String,
}

impl UpdateJob {
    pub fn new(path: &str, state: &'static str, message: String) -> Self {
        Self {
            path: path.to_string(),
            state,
            message,
        }
    }
}

#[cfg(test)]
mod one_flight_tests {
    use super::*;

    #[test]
    fn a_job_asked_for_while_it_runs_is_not_started_again() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (ran, runs) = std::sync::mpsc::channel();
        let first = ran.clone();
        run_exclusive(&BUSY, move || {
            let _ = held.recv();
            let _ = first.send(1);
        });
        let second = ran.clone();
        run_exclusive(&BUSY, move || {
            let _ = second.send(2);
        });
        release.send(()).expect("release");
        let wait = std::time::Duration::from_secs(5);
        assert_eq!(runs.recv_timeout(wait), Ok(1));
        for _ in 0..1000 {
            if !BUSY.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        run_exclusive(&BUSY, move || {
            let _ = ran.send(3);
        });
        assert_eq!(runs.recv_timeout(wait), Ok(3));
    }
}
