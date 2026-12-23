//! A file that says its writer is alive: rewritten when the reported state changes and at least
//! every interval, and removed on a clean stop.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub enum HeartbeatEvent {
    /// The first write succeeded.
    Published,
    /// A write failed; reported once until a write succeeds again.
    WriteFailed(String),
}

pub struct HeartbeatConfig {
    pub path: PathBuf,
    pub thread_name: String,
    /// The longest a record stays without being rewritten.
    pub every: Duration,
    /// How often the state is read.
    pub poll: Duration,
}

pub struct Heartbeat {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// How the writer thread ended and whether the file went.
pub struct HeartbeatStopped {
    pub thread: std::thread::Result<()>,
    pub removed: io::Result<()>,
}

impl Heartbeat {
    pub fn start(
        config: HeartbeatConfig,
        mut state: impl FnMut() -> String + Send + 'static,
        mut record: impl FnMut(&str) -> Vec<u8> + Send + 'static,
        mut on_event: impl FnMut(HeartbeatEvent) + Send + 'static,
    ) -> io::Result<Heartbeat> {
        let HeartbeatConfig {
            path,
            thread_name,
            every,
            poll,
        } = config;
        let stop = Arc::new(AtomicBool::new(false));
        let (stopping, target) = (stop.clone(), path.clone());
        let thread = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let mut last: Option<(String, Instant)> = None;
                let mut failed = false;
                let mut first = true;
                while !stopping.load(Ordering::SeqCst) {
                    let current = state();
                    let changed = last.as_ref().is_none_or(|(old, _)| *old != current);
                    let due = last.as_ref().is_none_or(|(_, at)| at.elapsed() >= every);
                    if changed || due {
                        match crate::write_atomic(&target, &record(&current)) {
                            Ok(()) => {
                                if std::mem::take(&mut first) {
                                    on_event(HeartbeatEvent::Published);
                                }
                                failed = false;
                                last = Some((current, Instant::now()));
                            }
                            Err(error) => {
                                if !std::mem::replace(&mut failed, true) {
                                    on_event(HeartbeatEvent::WriteFailed(error.to_string()));
                                }
                            }
                        }
                    }
                    std::thread::park_timeout(poll);
                }
            })?;
        Ok(Heartbeat { path, stop, thread })
    }

    pub fn stop(self) -> HeartbeatStopped {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.thread().unpark();
        let thread = self.thread.join();
        HeartbeatStopped {
            thread,
            removed: std::fs::remove_file(&self.path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_once_and_removes_the_file_on_stop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alive.json");
        let (events, seen) = std::sync::mpsc::channel();
        let heartbeat = Heartbeat::start(
            HeartbeatConfig {
                path: path.clone(),
                thread_name: "heartbeat-test".into(),
                every: Duration::from_millis(5),
                poll: Duration::from_millis(5),
            },
            || "up".to_string(),
            |state| state.as_bytes().to_vec(),
            move |event| {
                if matches!(event, HeartbeatEvent::Published) {
                    let _ = events.send(());
                }
            },
        )
        .unwrap();
        seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"up");
        let stopped = heartbeat.stop();
        assert!(stopped.thread.is_ok());
        assert!(stopped.removed.is_ok());
        assert!(!path.exists());
        assert!(seen.try_recv().is_err());
    }
}
