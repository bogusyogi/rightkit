//! Keeps a scanned folder current: follows its change reports, gathers the folders that changed and
//! hands them to the host, which owns the index, its events and its saving.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use rightkit_file_watch::WatchCursor;
use rightkit_file_watch::{Granularity, TypedOptions, TypedWatcher, WatchEvent};

const POLL: Duration = Duration::from_millis(1_000);
const IDLE_POLL: Duration = Duration::from_millis(5_000);
const MAX_DIRS: usize = 20_000;
#[cfg(target_os = "macos")]
const LATENCY: Duration = Duration::from_millis(500);
const OVERFLOW_REWALK_GAP: Duration = Duration::from_secs(300);
#[cfg(not(target_os = "macos"))]
const STAT_BUDGET: usize = 4_096;
#[cfg(not(target_os = "macos"))]
const WINDOWS_BUFFER_BYTES: u32 = 256 * 1024;

#[derive(Default)]
struct Pending {
    dirs: BTreeSet<PathBuf>,
    overflow: bool,
    lost: bool,
}

/// What only the host knows about one followed folder.
pub trait Host: Send + 'static {
    /// Runs first on the watch thread, to tag or lower it.
    fn thread_started(&mut self) {}
    /// The host's own state folder, whose changes are not reported (not used on macOS).
    fn own_state(&self) -> PathBuf;
    fn log(&self, line: &str);
    /// The index can no longer be trusted to be current.
    fn stale(&mut self);
    /// Folders that changed; `lost` asks for a bounded re-read of the whole scanned folder.
    fn apply(&mut self, changes: Vec<PathBuf>, lost: bool);
    fn save_if_due(&mut self);
}

/// The volume's current change id, or 0 where there is none.
pub fn current_event_id() -> u64 {
    TypedWatcher::current_cursor("/").map_or(0, |cursor| cursor.event_id())
}

/// One live watch at a time: starting or stopping ends the one before.
pub struct LiveRefresh {
    generation: AtomicU64,
    /// The generation that has a change watch running, or 0.
    running: AtomicU64,
}

impl LiveRefresh {
    pub const fn new() -> Self {
        LiveRefresh {
            generation: AtomicU64::new(0),
            running: AtomicU64::new(0),
        }
    }

    /// Whether the watch that was last started is following its folder now.
    pub fn live(&self) -> bool {
        let running = self.running.load(Ordering::SeqCst);
        running != 0 && self.current(running)
    }

    /// `log_failure` reports a watch thread that could not be started.
    pub fn start<H: Host>(
        &'static self,
        thread_name: &str,
        mut host: H,
        root: PathBuf,
        since: u64,
        log_failure: impl FnOnce(&str),
    ) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let spawned = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                host.thread_started();
                self.follow(&mut host, &root, since, generation);
                // Only its own mark: a newer watch may already have set one.
                let _ = self.running.compare_exchange(
                    generation,
                    0,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
            });
        if let Err(error) = spawned {
            log_failure(&format!("live refresh did not start: {error}"));
        }
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    fn follow<H: Host>(&self, host: &mut H, root: &Path, since: u64, generation: u64) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if std::fs::symlink_metadata(root)
                .map(|m| {
                    m.file_type().is_symlink()
                        || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                })
                .unwrap_or(true)
            {
                host.log(
                    "live refresh unavailable: the scanned folder is a link or cannot be read",
                );
                return;
            }
        }
        let watcher = match TypedWatcher::watch_with(root, options(root, since, &host.own_state()))
        {
            Ok(watcher) => watcher,
            Err(error) => {
                host.log(&format!(
                    "live refresh unavailable: the change watch did not start ({error})"
                ));
                return;
            }
        };
        // `fetch_max`: a slow older start must not take the place of a newer one.
        self.running.fetch_max(generation, Ordering::SeqCst);
        let mut last_rewalk: Option<Instant> = None;
        let mut poll = POLL;
        while self.current(generation) {
            rightkit_wait::named("watch follow pause").settle(poll);
            if !self.current(generation) {
                break;
            }
            let pending = take(&watcher);
            if pending.lost {
                host.log("live refresh stopped: the change watch lost track of the scanned folder");
                host.stale();
                break;
            }
            let overflowed = pending.overflow;
            let changes: Vec<PathBuf> = pending.dirs.into_iter().collect();
            poll = if changes.is_empty() && !overflowed {
                IDLE_POLL
            } else {
                POLL
            };
            let mut lost = false;
            let mut lost_events = false;
            if pending.overflow {
                if last_rewalk.is_none_or(|at| at.elapsed() >= OVERFLOW_REWALK_GAP) {
                    last_rewalk = Some(Instant::now());
                    host.log(
                        "live refresh: change reports were dropped, re-reading the scanned folder (bounded)",
                    );
                    lost = true;
                } else {
                    lost_events = true;
                }
            }
            host.apply(changes, lost);
            if lost_events {
                host.stale();
            }
            host.save_if_due();
        }
    }
}

impl Default for LiveRefresh {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
fn replay_cursor(root: &Path, since: u64) -> Option<WatchCursor> {
    if since == 0 {
        return None;
    }
    let mut bytes = TypedWatcher::current_cursor(root)?.to_bytes();
    bytes[WatchCursor::ENCODED_LEN - 8..].copy_from_slice(&since.to_le_bytes());
    WatchCursor::from_bytes(&bytes)
}

#[cfg(target_os = "macos")]
fn options(root: &Path, since: u64, _own_state: &Path) -> TypedOptions {
    let options = TypedOptions::new()
        .granularity(Granularity::Directory)
        .latency(LATENCY);
    match replay_cursor(root, since) {
        Some(cursor) => options.replay_from(cursor),
        None => options,
    }
}

#[cfg(not(target_os = "macos"))]
fn options(_root: &Path, _since: u64, own_state: &Path) -> TypedOptions {
    TypedOptions::new()
        .granularity(Granularity::File)
        .windows_buffer_bytes(WINDOWS_BUFFER_BYTES)
        .exclude_prefix(own_state.to_path_buf())
        .exclude_with(is_registry_hive)
}

#[cfg(not(target_os = "macos"))]
fn is_registry_hive(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("ntuser.dat"))
}

fn collect(
    event: WatchEvent,
    pending: &mut Pending,
    #[cfg(not(target_os = "macos"))] stats: &mut usize,
) {
    #[cfg(target_os = "macos")]
    let folders: Vec<PathBuf> = match event {
        WatchEvent::Create(path) | WatchEvent::Modify(path) | WatchEvent::Delete(path) => {
            vec![path]
        }
        WatchEvent::Rename { from, to } => vec![from, to],
        WatchEvent::Error(_) => {
            pending.lost = true;
            return;
        }
        WatchEvent::Overflow => {
            pending.overflow = true;
            return;
        }
    };
    #[cfg(not(target_os = "macos"))]
    let folders: Vec<PathBuf> = {
        let parent = |path: &Path| path.parent().map(Path::to_path_buf);
        match event {
            WatchEvent::Create(path) | WatchEvent::Delete(path) => {
                parent(&path).into_iter().collect()
            }
            WatchEvent::Modify(path) => {
                if *stats < STAT_BUDGET {
                    *stats += 1;
                    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
                        return;
                    }
                }
                parent(&path).into_iter().collect()
            }
            WatchEvent::Rename { from, to } => {
                parent(&from).into_iter().chain(parent(&to)).collect()
            }
            WatchEvent::Error(_) => {
                pending.lost = true;
                return;
            }
            WatchEvent::Overflow => {
                pending.overflow = true;
                return;
            }
        }
    };
    if !pending.overflow {
        pending.dirs.extend(folders);
        if pending.dirs.len() > MAX_DIRS {
            pending.dirs.clear();
            pending.overflow = true;
        }
    }
}

fn take(watcher: &TypedWatcher) -> Pending {
    let mut pending = Pending::default();
    #[cfg(not(target_os = "macos"))]
    let mut stats = 0usize;
    loop {
        match watcher.try_recv() {
            Ok(event) => collect(
                event,
                &mut pending,
                #[cfg(not(target_os = "macos"))]
                &mut stats,
            ),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                pending.lost = true;
                break;
            }
        }
    }
    pending
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_live_before_a_watch_runs() {
        assert!(!LiveRefresh::new().live());
    }

    struct Quiet(PathBuf);

    impl Host for Quiet {
        fn own_state(&self) -> PathBuf {
            self.0.clone()
        }
        fn log(&self, _line: &str) {}
        fn stale(&mut self) {}
        fn apply(&mut self, _changes: Vec<PathBuf>, _lost: bool) {}
        fn save_if_due(&mut self) {}
    }

    #[test]
    fn a_stopped_watch_is_not_live() {
        static WATCH: LiveRefresh = LiveRefresh::new();
        let root = std::env::temp_dir().join(format!("rightkit-live-{}", std::process::id()));
        std::fs::create_dir_all(root.join("followed")).unwrap();
        let host = Quiet(root.join("state"));
        WATCH.start("live-test", host, root.join("followed"), 0, |line| {
            panic!("{line}")
        });
        let started = Instant::now();
        while !WATCH.live() && started.elapsed() < Duration::from_secs(10) {
            rightkit_wait::named("live test start").settle(Duration::from_millis(20));
        }
        assert!(WATCH.live());
        WATCH.stop();
        assert!(!WATCH.live());
        std::fs::remove_dir_all(root).unwrap();
    }
}
