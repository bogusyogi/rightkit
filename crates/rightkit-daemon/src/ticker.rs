//! Periodic work and a heartbeat record for a daemon host (issue #376).
//!
//! [`spawn_ticker`] runs a closure every interval on its own thread until a [`StopToken`] is
//! triggered. [`spawn_heartbeat`] is a ticker that writes a small JSON record (`pid`, `updated_ms`
//! and the caller's `state`) atomically to a path, so a supervisor or a client can read it. Both
//! end on the first tick after the stop and do no work after it. A write failure is reported to
//! the caller's `on_error` and the heartbeat keeps going.

use crate::record::{write_atomic, write_atomic_with};
use crate::stop::StopToken;
use serde_json::{json, Value};
use std::io;
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Run `tick` every `interval` until `stop` is triggered. The first tick comes one interval after
/// the spawn. The thread is named `rk-ticker`.
pub fn spawn_ticker(
    interval: Duration,
    stop: StopToken,
    mut tick: impl FnMut() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("rk-ticker".into())
        .spawn(move || loop {
            if stop.wait(interval).is_some() {
                break;
            }
            tick();
        })
}

/// The heartbeat record: `pid`, `updated_ms` (milliseconds since the Unix epoch) and `state`.
pub fn heartbeat_record(state: Value) -> Value {
    let updated_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    json!({"pid": std::process::id(), "updated_ms": updated_ms, "state": state})
}

/// Write a heartbeat record to `path` now and then every `interval`, until `stop` is triggered.
/// `state` is called for each write. Writes go through [`write_atomic`], so a reader never sees a
/// partial record. A failed write is passed to `on_error`; the next interval tries again.
pub fn spawn_heartbeat(
    path: PathBuf,
    interval: Duration,
    stop: StopToken,
    state: impl Fn() -> Value + Send + 'static,
    mut on_error: impl FnMut(&io::Error) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let write = move |path: &PathBuf, state: &dyn Fn() -> Value| {
        let body = serde_json::to_vec(&heartbeat_record(state()))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        write_atomic(path, &body)
    };
    std::thread::Builder::new()
        .name("rk-heartbeat".into())
        .spawn(move || loop {
            if let Err(e) = write(&path, &state) {
                on_error(&e);
            }
            if stop.wait(interval).is_some() {
                break;
            }
        })
}

/// How [`spawn_heartbeat_with`] paces its writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartbeatOptions {
    /// How often an unchanged state is rewritten (the liveness beat): without `fsync`.
    pub interval: Duration,
    /// How often the state is looked at to see whether it changed. A change is written at once
    /// (durably) at the next look, so this bounds how late a change reaches the record. Clamped to
    /// `1 ms..=interval`.
    pub poll: Duration,
}

impl Default for HeartbeatOptions {
    /// A 5 s liveness beat and a 1 s change poll, the cadence of Pulse's resident engine.
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(5),
            poll: Duration::from_secs(1),
        }
    }
}

/// [`spawn_heartbeat`] that does not wear the disk (rightkit#1035). `state` is read every
/// [`poll`](HeartbeatOptions::poll). When it differs from the state last written, the record is
/// written durably at once ([`write_atomic`]: a reader and a crash both see the change). When it is
/// unchanged the record is only rewritten, without `fsync`
/// (`write_atomic_with` with `durable` false), once per [`interval`](HeartbeatOptions::interval),
/// so `updated_ms` still advances and a reader can tell a live host from a dead one. The first
/// write is durable and immediate. A failed write is passed to `on_error` and the next look tries
/// again (a failed change is still a change, so it is retried durably).
///
/// `state` must be cheap: it runs once per poll. The thread is named `rk-heartbeat` and ends on the
/// first look after `stop`.
pub fn spawn_heartbeat_with(
    path: PathBuf,
    options: HeartbeatOptions,
    stop: StopToken,
    state: impl Fn() -> Value + Send + 'static,
    on_error: impl FnMut(&io::Error) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    spawn_heartbeat_named("rk-heartbeat", path, options, stop, state, on_error)
}

/// [`spawn_heartbeat_with`] on a thread of the caller's naming.
pub fn spawn_heartbeat_named(
    thread_name: &str,
    path: PathBuf,
    options: HeartbeatOptions,
    stop: StopToken,
    state: impl Fn() -> Value + Send + 'static,
    on_error: impl FnMut(&io::Error) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let poll = options.poll_within_interval();
    heartbeat_thread(
        thread_name,
        path,
        options.interval,
        state,
        on_error,
        move |_, _| stop.wait(poll).is_some(),
    )
}

/// [`spawn_heartbeat_named`] that does not poll: it sleeps until the next write is due or until
/// `due_in` says the state will change by itself, and looks early on [`StopSource::nudge`], which
/// the owner of the state calls on every other change. `options.poll` is only the retry after a
/// failed write.
///
/// [`StopSource::nudge`]: crate::stop::StopSource::nudge
pub fn spawn_heartbeat_on_deadlines(
    thread_name: &str,
    path: PathBuf,
    options: HeartbeatOptions,
    stop: StopToken,
    state: impl Fn() -> Value + Send + 'static,
    due_in: impl Fn() -> Option<Duration> + Send + 'static,
    on_error: impl FnMut(&io::Error) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let mut seen = 0;
    heartbeat_thread(
        thread_name,
        path,
        options.interval,
        state,
        on_error,
        move |since_write, failed| {
            let wait = next_look(since_write, failed, options, due_in());
            stop.wait_or_nudge(&mut seen, wait).is_some()
        },
    )
}

impl HeartbeatOptions {
    fn poll_within_interval(self) -> Duration {
        self.poll
            .max(Duration::from_millis(1))
            .min(self.interval.max(Duration::from_millis(1)))
    }
}

/// How long a deadline heartbeat may sleep: to the next liveness write or the state's own next
/// change, whichever is first; after a failed write, one poll.
fn next_look(
    since_write: Option<Duration>,
    failed: bool,
    options: HeartbeatOptions,
    due_in: Option<Duration>,
) -> Duration {
    let poll = options.poll_within_interval();
    let beat = match since_write {
        Some(since) if !failed => options.interval.saturating_sub(since),
        _ => poll,
    };
    due_in
        .map_or(beat, |due| beat.min(due))
        .max(Duration::from_millis(1))
}

/// The write loop; `pause` gets the age of the last write and whether the latest one failed, and
/// returns true to end.
fn heartbeat_thread(
    thread_name: &str,
    path: PathBuf,
    interval: Duration,
    state: impl Fn() -> Value + Send + 'static,
    mut on_error: impl FnMut(&io::Error) + Send + 'static,
    mut pause: impl FnMut(Option<Duration>, bool) -> bool + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            let mut last: Option<(Value, std::time::Instant)> = None;
            loop {
                let now_state = state();
                let changed = last.as_ref().is_none_or(|(v, _)| *v != now_state);
                let due = last.as_ref().is_none_or(|(_, at)| at.elapsed() >= interval);
                let mut failed = false;
                if changed || due {
                    let written = serde_json::to_vec(&heartbeat_record(now_state.clone()))
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
                        .and_then(|body| write_atomic_with(&path, &body, changed));
                    match written {
                        Ok(()) => last = Some((now_state, std::time::Instant::now())),
                        Err(e) => {
                            failed = true;
                            on_error(&e);
                        }
                    }
                }
                if pause(last.as_ref().map(|(_, at)| at.elapsed()), failed) {
                    break;
                }
            }
        })
}

/// Beat the `heartbeat_ms` and `state` fields of this process's own `service.json`
/// ([`ServiceRecord`](crate::ServiceRecord), rightkit#404) with the same two rules as
/// [`spawn_heartbeat_with`]: a change of `state` is written durably at once, an unchanged state is
/// rewritten without `fsync` once per interval. The record must exist and be this process's (its
/// `pid` equals [`std::process::id`]); a record that is missing, unreadable or another process's
/// is reported to `on_error` and never overwritten, so a host that lost its election does not
/// clobber the winner. Only `heartbeat_ms` and `state` change.
pub fn spawn_record_heartbeat(
    suite: crate::Suite,
    service: String,
    options: HeartbeatOptions,
    stop: StopToken,
    state: impl Fn() -> String + Send + 'static,
    mut on_error: impl FnMut(&io::Error) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let path = crate::record_path(&suite, &service);
    let poll = options
        .poll
        .max(Duration::from_millis(1))
        .min(options.interval.max(Duration::from_millis(1)));
    let interval = options.interval;
    std::thread::Builder::new()
        .name("rk-record-heartbeat".into())
        .spawn(move || {
            let mut last: Option<(String, std::time::Instant)> = None;
            loop {
                let now_state = state();
                let changed = last.as_ref().is_none_or(|(v, _)| *v != now_state);
                let due = last.as_ref().is_none_or(|(_, at)| at.elapsed() >= interval);
                if changed || due {
                    let written = (|| -> io::Result<()> {
                        let mut record =
                            crate::try_read_record(&suite, &service)?.ok_or_else(|| {
                                io::Error::new(io::ErrorKind::NotFound, "no service record")
                            })?;
                        if record.pid != std::process::id() {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "the service record belongs to another process",
                            ));
                        }
                        record.heartbeat_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        record.state = now_state.clone();
                        let body = serde_json::to_vec_pretty(&record)
                            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                        write_atomic_with(&path, &body, changed)
                    })();
                    match written {
                        Ok(()) => last = Some((now_state, std::time::Instant::now())),
                        Err(e) => on_error(&e),
                    }
                }
                if stop.wait(poll).is_some() {
                    break;
                }
            }
        })
}

/// Remove a heartbeat record only when its `pid` is this process's. `Ok` when it is not ours.
///
/// # Errors
///
/// The removal's own error.
pub fn remove_heartbeat_if_ours(path: &std::path::Path) -> io::Result<()> {
    let ours = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|record| record["pid"].as_u64())
        == Some(u64::from(std::process::id()));
    if ours {
        std::fs::remove_file(path)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::{StopCause, StopSource};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    #[test]
    fn a_ticker_ticks_until_stopped_and_then_no_more() {
        let source = StopSource::new();
        let count = Arc::new(AtomicU32::new(0));
        let c = count.clone();
        let handle = spawn_ticker(Duration::from_millis(5), source.token(), move || {
            c.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while count.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "the ticker never ran");
            std::thread::yield_now();
        }
        source.trigger(StopCause::Requested);
        handle.join().unwrap();
        // The thread has ended on join, so no tick can come after it.
        let at_stop = count.load(Ordering::SeqCst);
        assert!(at_stop >= 1, "the ticker ran");
        assert_eq!(
            count.load(Ordering::SeqCst),
            at_stop,
            "no tick after the stop"
        );
    }

    #[test]
    fn a_deadline_heartbeat_sleeps_to_the_nearest_deadline() {
        let secs = Duration::from_secs;
        let options = HeartbeatOptions::default();
        assert_eq!(next_look(Some(secs(2)), false, options, None), secs(3));
        assert_eq!(
            next_look(Some(secs(2)), false, options, Some(secs(1))),
            secs(1)
        );
        assert_eq!(
            next_look(Some(secs(2)), false, options, Some(secs(30))),
            secs(3)
        );
        assert_eq!(next_look(Some(secs(9)), true, options, None), secs(1));
        assert_eq!(next_look(None, true, options, None), secs(1));
    }

    #[test]
    fn a_heartbeat_record_has_pid_time_and_state() {
        let record = heartbeat_record(json!({"phase": "ready"}));
        assert_eq!(record["pid"], std::process::id());
        assert_eq!(record["state"]["phase"], "ready");
        assert!(record["updated_ms"].as_u64().unwrap_or(0) > 0);
    }
}
