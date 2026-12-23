//! One worker thread. The recording path only enqueues; the worker processes commands strictly
//! in order.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use super::backend::{Backend, Lifecycle};

enum Command {
    Begin(String),
    Restore(String, String),
    RestoreAny(String),
    RestoreAnyAcknowledged(String, Sender<()>),
}

struct Worker {
    tx: Mutex<Sender<Command>>,
}

impl Worker {
    fn spawn<B: Backend + Send + 'static>(backend: B) -> Worker {
        let (tx, rx) = mpsc::channel::<Command>();
        let result = std::thread::Builder::new()
            .name("media-control".into())
            .spawn(move || {
                let lifecycle = Lifecycle::new(backend);
                for command in rx {
                    match command {
                        Command::Begin(session) => lifecycle.begin(&session),
                        Command::Restore(session, reason) => {
                            crate::event("media_restore_for_session", &reason);
                            lifecycle.restore_for_session(&session);
                        }
                        Command::RestoreAny(reason) => {
                            crate::event("media_restore_any", &reason);
                            lifecycle.restore_any();
                        }
                        Command::RestoreAnyAcknowledged(reason, done) => {
                            crate::event("media_restore_any", &reason);
                            lifecycle.restore_any();
                            let _ = done.send(());
                        }
                    }
                }
            });
        if let Err(error) = result {
            // A failed spawn must degrade media control to a no-op, never take the process down.
            // `rx` was dropped with the unspawned closure, so `send` below discards every command.
            crate::event("media_worker_spawn_failed", &format!("{error}"));
        }
        Worker { tx: Mutex::new(tx) }
    }

    fn send(&self, command: Command) -> bool {
        match self.tx.lock() {
            Ok(tx) => tx.send(command).is_ok(),
            Err(_) => false,
        }
    }
}

static WORKER: OnceLock<Worker> = OnceLock::new();

/// Install a host-supplied backend. Call once, before the first recording. Returns false when a
/// backend (this one or the built-in one) is already running; the given backend is then dropped.
pub fn install_backend<B: Backend + Send + 'static>(backend: B) -> bool {
    let mut slot = Some(backend);
    WORKER.get_or_init(|| Worker::spawn(slot.take().expect("backend present on first init")));
    slot.is_none()
}

/// The running worker: a host-installed backend, else the built-in one where this crate has one
/// (Windows). `None` means no backend, so every call is a no-op.
fn worker() -> Option<&'static Worker> {
    #[cfg(target_os = "windows")]
    {
        Some(WORKER.get_or_init(|| Worker::spawn(super::win::WinBackend::default())))
    }
    #[cfg(not(target_os = "windows"))]
    {
        WORKER.get()
    }
}

/// Pause every player observed playing and record it against this recording session.
pub fn begin_for_session(session_id: &str) {
    if session_id.is_empty() {
        return;
    }
    if let Some(worker) = worker() {
        worker.send(Command::Begin(session_id.to_string()));
    }
}

/// Resume media owned by one recording session. `reason` is an outcome code.
pub fn restore_for_session(session_id: &str, reason: &str) {
    if session_id.is_empty() {
        return;
    }
    if let Some(worker) = worker() {
        worker.send(Command::Restore(session_id.to_string(), reason.to_string()));
    }
}

/// Lifecycle cleanup for shutdown and watchdog paths: resume everything any session paused. Never
/// persists ownership for replay after restart.
pub fn restore_any(reason: &str) {
    if let Some(worker) = worker() {
        worker.send(Command::RestoreAny(reason.to_string()));
    }
}

/// Like [`restore_any`], but waits up to `timeout` until the worker has processed the command and
/// every earlier one. Returns true when it has; false when there is no backend, the worker is gone
/// or the bound passed first. For the quit path, where the process would otherwise exit before the
/// worker runs.
pub fn restore_any_blocking(reason: &str, timeout: std::time::Duration) -> bool {
    let Some(worker) = worker() else {
        return false;
    };
    let (done, processed) = mpsc::channel::<()>();
    if !worker.send(Command::RestoreAnyAcknowledged(reason.to_string(), done)) {
        return false;
    }
    processed.recv_timeout(timeout).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{FakeBackend, FakePlayer};
    use std::time::Duration;

    /// The race the worker exists for: stop arrives while start is still
    /// probing. FIFO processing means the stop restores what the start
    /// paused, instead of finding nothing and leaving playback paused.
    #[test]
    fn worker_serializes_a_stop_that_arrives_during_a_slow_start() {
        let backend = FakeBackend::new(&[("a", true)]);
        let (on_play, played) = mpsc::channel();
        backend.state.lock().unwrap().on_play = Some(on_play);
        let worker = Worker::spawn(backend.clone());
        // Holding the fake's state keeps the start inside its probe until both are queued.
        let slow_probe = backend.state.lock().unwrap();
        worker.send(Command::Begin("s1".into()));
        worker.send(Command::Restore("s1".into(), "stop".into()));
        drop(slow_probe);
        assert_eq!(
            played.recv_timeout(Duration::from_secs(10)),
            Ok(FakePlayer("a"))
        );
        assert_eq!(backend.pause_calls(), vec![FakePlayer("a")]);
        assert_eq!(backend.play_calls(), vec![FakePlayer("a")]);
        assert!(
            backend.state.lock().unwrap().players[0].1,
            "playback restored"
        );
    }
}
