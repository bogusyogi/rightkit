//! The two threads that run the [`crate::sessions`] scanners: folder watches kept to what the
//! scanners want, a wake on writes, and the news of a finished or blocked session. The host
//! gives the switches, the thread names and what to do with each finding.

use crate::notice::Kind;
use crate::sessions::{BlockedScanner, CLAUDE, FinishScanner, Session, SessionHost};
use rightkit_file_watch::{FolderChanges, FolderWatch, watch_folder};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, Once, PoisonError};
use std::time::Duration;

const RECORDS_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
pub struct WatchNames {
    pub finish_thread: &'static str,
    pub records_thread: &'static str,
    /// The folder watch threads of the finish scanner, by provider index.
    pub finish_folder_threads: [&'static str; 2],
    pub records_folder_thread: &'static str,
    /// What the finish thread's sleep is waiting for.
    pub finish_wait: &'static str,
    /// How often a folder that cannot be watched is tried again.
    pub missing_retry: Duration,
    /// How long a finished session counts as recent.
    pub finished_shown_secs: u64,
}

/// A turn that ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended<'a> {
    Finished {
        provider: usize,
    },
    /// The session of this name stopped to ask.
    Blocked {
        name: &'a str,
    },
}

impl Ended<'_> {
    /// The kind of card an ended turn becomes.
    pub fn kind(self) -> Kind {
        match self {
            Ended::Finished { .. } => Kind::Finished,
            Ended::Blocked { .. } => Kind::Blocked,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchThread {
    Finish,
    Records,
}

pub trait WatchHost: SessionHost + Sync {
    /// Whether sessions are to be watched at all.
    fn watching(&self) -> bool;
    /// Whether work is leased, which checks oftener.
    fn leased(&self) -> bool;
    fn notifications(&self) -> bool;
    /// Whether an ended turn is announced, not only sounded.
    fn announces_end(&self) -> bool;
    /// The sound of an ended turn that is not announced, if wanted.
    fn end_sound(&self, ended: Ended<'_>);
    fn announce(&self, ended: Ended<'_>);
    fn set_working(&self, provider: usize, working: bool);
    fn set_sessions(&self, provider: usize, newest: Vec<Session>);
    fn wake(&self);
    fn unproven(&self, pid: &str);
    fn thread_failed(&self, thread: WatchThread, error: &std::io::Error);
    fn watch_failed(&self, name: &str, error: &std::io::Error);
}

pub struct SessionWatch {
    names: WatchNames,
    started: Once,
    muted: [AtomicBool; 2],
    finished_at: [AtomicU64; 2],
    finished_process: Mutex<Option<(u32, u64)>>,
    written: [AtomicBool; 2],
    records_written: (Mutex<bool>, Condvar),
}

fn now_secs() -> u64 {
    (rightkit_time::unix_millis_now().max(0) / 1000) as u64
}

impl SessionWatch {
    pub const fn new(names: WatchNames) -> Self {
        Self {
            names,
            started: Once::new(),
            muted: [AtomicBool::new(false), AtomicBool::new(false)],
            finished_at: [AtomicU64::new(0), AtomicU64::new(0)],
            finished_process: Mutex::new(None),
            written: [AtomicBool::new(true), AtomicBool::new(true)],
            records_written: (Mutex::new(false), Condvar::new()),
        }
    }

    pub fn set_muted(&self, muted: [bool; 2]) {
        for (flag, muted) in self.muted.iter().zip(muted) {
            flag.store(muted, Ordering::Relaxed);
        }
    }

    /// Starts the two threads, once.
    pub fn start<H: WatchHost>(&'static self, host: &'static H) {
        self.started.call_once(|| {
            if let Err(error) = std::thread::Builder::new()
                .name(self.names.finish_thread.into())
                .spawn(move || self.finish_loop(host))
            {
                host.thread_failed(WatchThread::Finish, &error);
            }
            if let Err(error) = std::thread::Builder::new()
                .name(self.names.records_thread.into())
                .spawn(move || self.records_loop(host))
            {
                host.thread_failed(WatchThread::Records, &error);
            }
        });
    }

    /// Whether `provider` finished a moment ago.
    pub fn finished_recently(&self, provider: usize) -> bool {
        let at = self.finished_at[provider].load(Ordering::Relaxed);
        at != 0 && now_secs().saturating_sub(at) < self.names.finished_shown_secs
    }

    /// Whether `provider`'s ring shows a finish: it finished a moment ago and sessions are
    /// watched.
    pub fn lit<H: WatchHost>(&self, host: &H, provider: usize) -> bool {
        host.watching() && self.finished_recently(provider)
    }

    /// The process of the last announced finished session, as id and start time.
    pub fn finished_process(&self) -> Option<(u32, u64)> {
        *self
            .finished_process
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn watch<H: WatchHost>(
        &self,
        host: &H,
        name: &str,
        dir: PathBuf,
        on_change: impl Fn() + Send + 'static,
    ) -> FolderWatch {
        let changes = FolderChanges {
            subtree: true,
            names: true,
            writes: true,
        };
        let (watch, spawned) = watch_folder(
            name,
            dir,
            changes,
            self.names.missing_retry,
            move |_: &[String]| on_change(),
        );
        if let Err(error) = spawned {
            host.watch_failed(name, &error);
        }
        watch
    }

    fn finish_loop<H: WatchHost>(&'static self, host: &'static H) {
        let mut scanner = FinishScanner::default();
        let mut watches: Vec<(PathBuf, FolderWatch)> = Vec::new();
        let mut lit = [false; 2];
        loop {
            rightkit_wait::named(self.names.finish_wait).settle(scanner.next_wait(host.leased()));
            let mut lapsed = false;
            for (index, was) in lit.iter_mut().enumerate() {
                let now_lit = self.lit(host, index);
                lapsed |= *was && !now_lit;
                *was = now_lit;
            }
            if lapsed {
                host.wake();
            }
            if !host.watching() {
                scanner = FinishScanner::default();
                for index in 0..2 {
                    host.set_working(index, false);
                    host.set_sessions(index, Vec::new());
                }
                for (_, watch) in watches.drain(..) {
                    watch.stop();
                }
                continue;
            }
            let now = now_secs();
            if let Some(wanted) = scanner.folders(host, now) {
                watches.retain(|(dir, watch)| {
                    let keep = wanted.iter().any(|(want, _)| want == dir);
                    if !keep {
                        watch.stop();
                    }
                    keep
                });
                for (dir, index) in wanted {
                    if watches.iter().any(|(have, _)| *have == dir) {
                        continue;
                    }
                    let name = self.names.finish_folder_threads[index];
                    let watch = self.watch(host, name, dir.clone(), move || {
                        self.written[index].store(true, Ordering::Relaxed);
                    });
                    watches.push((dir, watch));
                    self.written[index].store(true, Ordering::Relaxed);
                }
            }
            for (index, written) in self.written.iter().enumerate() {
                if written.swap(false, Ordering::Relaxed) {
                    scanner.mark_written(index);
                }
            }
            let mut done = None;
            for scan in scanner.scan(host, now) {
                host.set_working(scan.provider, scan.working);
                host.set_sessions(scan.provider, scan.newest);
                if let Some(process) = scan.finished {
                    done = Some((scan.provider, process));
                }
            }
            if let Some((index, process)) = done {
                self.finished(host, index, process);
            }
        }
    }

    fn finished<H: WatchHost>(&self, host: &H, provider: usize, process: Option<(u32, u64)>) {
        if !host.watching() {
            return;
        }
        self.finished_at[provider].store(now_secs().max(1), Ordering::Relaxed);
        host.wake();
        if self.muted[provider].load(Ordering::Relaxed) || !host.notifications() {
            return;
        }
        let ended = Ended::Finished { provider };
        if !host.announces_end() {
            host.end_sound(ended);
            return;
        }
        *self
            .finished_process
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = process;
        host.announce(ended);
    }

    fn blocked<H: WatchHost>(&self, host: &H, name: &str) {
        if !host.watching() || self.muted[CLAUDE].load(Ordering::Relaxed) || !host.notifications() {
            return;
        }
        let ended = Ended::Blocked { name };
        if !host.announces_end() {
            host.end_sound(ended);
            return;
        }
        host.announce(ended);
    }

    fn signal_records(&self) {
        let (lock, condvar) = &self.records_written;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        condvar.notify_one();
    }

    fn records_loop<H: WatchHost>(&'static self, host: &'static H) {
        let mut watches: Vec<(PathBuf, FolderWatch)> = Vec::new();
        let mut scanner = BlockedScanner::default();
        loop {
            let signaled = {
                let (lock, condvar) = &self.records_written;
                let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                let (mut guard, _) = condvar
                    .wait_timeout_while(guard, RECORDS_WAIT, |written| !*written)
                    .unwrap_or_else(PoisonError::into_inner);
                std::mem::replace(&mut *guard, false)
            };
            if !host.watching() {
                for (_, watch) in watches.drain(..) {
                    watch.stop();
                }
                scanner.reset();
                continue;
            }
            let now = now_secs();
            let mut fresh = false;
            if let Some(dirs) = scanner.folders(host, now) {
                watches.retain(|(dir, watch)| {
                    let keep = dirs.contains(dir);
                    if !keep {
                        watch.stop();
                    }
                    keep
                });
                for dir in dirs {
                    if watches.iter().all(|(have, _)| *have != dir) {
                        let watch = self.watch(
                            host,
                            self.names.records_folder_thread,
                            dir.clone(),
                            move || self.signal_records(),
                        );
                        watches.push((dir, watch));
                        fresh = true;
                    }
                }
            }
            if !(signaled || fresh || scanner.due(now)) {
                continue;
            }
            let dirs: Vec<PathBuf> = watches.iter().map(|(dir, _)| dir.clone()).collect();
            let found = scanner.read(&dirs, rightkit_time::unix_millis_now() as u64);
            for pid in &found.unproven {
                host.unproven(pid);
            }
            for name in &found.names {
                self.blocked(host, name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: WatchNames = WatchNames {
        finish_thread: "finish",
        records_thread: "records",
        finish_folder_threads: ["claude", "codex"],
        records_folder_thread: "record-folders",
        finish_wait: "finish-wait",
        missing_retry: Duration::from_secs(1),
        finished_shown_secs: 60,
    };

    struct Watching(bool);

    impl SessionHost for Watching {
        fn process_alive(&self, _: u32, _: Option<u64>) -> bool {
            false
        }
        fn bytes_read(&self, _: u64) {}
        fn claude_session_dirs(&self) -> Vec<PathBuf> {
            Vec::new()
        }
    }

    impl WatchHost for Watching {
        fn watching(&self) -> bool {
            self.0
        }
        fn leased(&self) -> bool {
            false
        }
        fn notifications(&self) -> bool {
            false
        }
        fn announces_end(&self) -> bool {
            false
        }
        fn end_sound(&self, _: Ended<'_>) {}
        fn announce(&self, _: Ended<'_>) {}
        fn set_working(&self, _: usize, _: bool) {}
        fn set_sessions(&self, _: usize, _: Vec<Session>) {}
        fn wake(&self) {}
        fn unproven(&self, _: &str) {}
        fn thread_failed(&self, _: WatchThread, _: &std::io::Error) {}
        fn watch_failed(&self, _: &str, _: &std::io::Error) {}
    }

    #[test]
    fn a_ring_is_lit_only_by_a_recent_finish_that_is_watched() {
        let watch = SessionWatch::new(NAMES);
        assert!(!watch.lit(&Watching(true), 0));
        watch.finished_at[0].store(now_secs(), Ordering::Relaxed);
        assert!(watch.lit(&Watching(true), 0));
        assert!(!watch.lit(&Watching(true), 1));
        assert!(!watch.lit(&Watching(false), 0));
        watch.finished_at[0].store(now_secs() - NAMES.finished_shown_secs, Ordering::Relaxed);
        assert!(!watch.lit(&Watching(true), 0));
    }

    #[test]
    fn an_ended_turn_becomes_its_own_card() {
        assert_eq!(Ended::Finished { provider: 0 }.kind(), Kind::Finished);
        assert_eq!(Ended::Blocked { name: "one" }.kind(), Kind::Blocked);
    }
}
