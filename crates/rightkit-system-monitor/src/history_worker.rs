//! The one thread that samples a [`SystemHistory`] while a preference asks for it. The host spawns
//! the thread, wakes its own loop and logs; a switched-off preference pauses and the old thread is
//! joined before another starts.

use crate::system_history::{Sample, SystemHistory};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub trait HistoryHost: Send + Sync {
    fn spawn(&self, run: Box<dyn FnOnce() + Send>) -> Option<JoinHandle<()>>;
    /// The host's loop should call [`HistoryWorker::reconcile`] again.
    fn wake(&self);
    fn now_ms(&self) -> i64;
    fn unavailable(&self);
    /// The sampling thread ended; `phase` is `setting` or `shutdown`.
    fn joined(&self, phase: &'static str, panicked: bool);
    fn drain_timeout(&self);
}

#[derive(Default)]
struct Worker {
    wanted: bool,
    pending: bool,
    handle: Option<JoinHandle<()>>,
}

pub struct HistoryWorker {
    host: &'static dyn HistoryHost,
    history: OnceLock<SystemHistory>,
    closed: AtomicBool,
    done: AtomicBool,
    worker: Mutex<Worker>,
}

struct Completion(&'static HistoryWorker);

impl Drop for Completion {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Release);
        self.0.host.wake();
    }
}

impl HistoryWorker {
    pub fn new(host: &'static dyn HistoryHost) -> Self {
        HistoryWorker {
            host,
            history: OnceLock::new(),
            closed: AtomicBool::new(false),
            done: AtomicBool::new(false),
            worker: Mutex::default(),
        }
    }

    fn history(&self) -> &SystemHistory {
        self.history.get_or_init(|| {
            let history = SystemHistory::default();
            history.pause();
            history
        })
    }

    fn worker(&self) -> MutexGuard<'_, Worker> {
        self.worker.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn lease(&self, client: &str, ttl_ms: Option<u64>) -> bool {
        self.history().lease(client, ttl_ms)
    }

    pub fn samples(&self, since_ms: Option<u64>) -> Vec<Sample> {
        self.history().samples(since_ms)
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Whether a sampling thread has ended and waits to be joined.
    pub fn done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// Applies the preference (none when it was not re-read) and joins or starts the thread.
    pub fn reconcile(&'static self, enabled: Option<bool>) {
        let mut worker = self.worker();
        if self.closed() {
            return;
        }
        if let Some(enabled) = enabled {
            if enabled != worker.wanted {
                worker.wanted = enabled;
                worker.pending = enabled;
                if !enabled {
                    self.history().pause();
                }
            }
        }
        if self.done.swap(false, Ordering::AcqRel) {
            if let Some(handle) = worker.handle.take() {
                self.host.joined("setting", handle.join().is_err());
            }
        }
        if worker.pending && worker.handle.is_none() && self.history().resume() {
            worker.pending = false;
            worker.handle = self.host.spawn(Box::new(move || {
                let _finished = Completion(self);
                if self.history().run(|| self.host.now_ms()).is_err() {
                    self.host.unavailable();
                }
            }));
            if worker.handle.is_none() {
                self.history().pause();
            }
        }
    }

    pub fn request_stop(&self) {
        self.closed.store(true, Ordering::Release);
        self.history().stop();
        self.host.wake();
    }

    /// Stops, then waits at most `timeout` for the thread to end.
    pub fn finish_stop(&self, timeout: Duration) {
        self.request_stop();
        let start = Instant::now();
        loop {
            let acquired = match self.worker.try_lock() {
                Ok(guard) => Some(guard),
                Err(std::sync::TryLockError::Poisoned(err)) => Some(err.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => None,
            };
            if let Some(mut worker) = acquired {
                match worker.handle.as_ref() {
                    None => return,
                    Some(handle) if handle.is_finished() => {
                        if let Some(handle) = worker.handle.take() {
                            self.host.joined("shutdown", handle.join().is_err());
                        }
                        return;
                    }
                    Some(_) => {}
                }
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                self.host.drain_timeout();
                return;
            }
            rightkit_wait::named("rightkit-system-monitor history finish_stop pause")
                .settle(remaining.min(Duration::from_millis(10)));
        }
    }
}
