//! The supervisor of the sidecar process and the lease calls made to it.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rightkit_child_process::{OwnedChild, OwnedCommand};
use rightkit_sidecar::{read_json_line, write_json_line_flush, FrameError};
use serde_json::{json, Value};

use crate::MAX_LINE;

const READY_TIMEOUT: Duration = Duration::from_secs(20);
const REVOKE_TIMEOUT: Duration = Duration::from_secs(10);
const QUIT_GRACE: Duration = Duration::from_secs(3);
const REAPER_PERIOD: Duration = Duration::from_secs(15);

/// The limits the application chooses for its sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientLimits {
    /// Passed to the sidecar as `--cache-limit-bytes` when set. Leave it `None` for a sidecar that does not take the
    /// argument.
    pub cache_limit_bytes: Option<u64>,
    /// With no lease and no open in flight for this long the sidecar is stopped.
    pub idle_stop: Duration,
    /// How long `lease` waits for the sidecar's answer. Keep it above the sidecar's own open timeout.
    pub open_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamError {
    /// The sidecar binary could not be started or did not become ready.
    Launch(String),
    /// The input was refused before anything was sent (a malformed info hash, for example).
    Invalid(String),
    /// The sidecar answered with an error (`open_failed`, `open_timeout`, …).
    Failed { code: String, message: String },
    /// No answer in time.
    Timeout,
    /// The sidecar exited while the request was outstanding.
    Exited,
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamError::Launch(e) => write!(f, "stream server could not start: {e}"),
            StreamError::Invalid(e) => write!(f, "refused: {e}"),
            StreamError::Failed { code, message } => write!(f, "{code}: {message}"),
            StreamError::Timeout => write!(f, "stream server did not answer in time"),
            StreamError::Exited => write!(f, "stream server exited"),
        }
    }
}

impl std::error::Error for StreamError {}

/// The right to read one file from the stream server.
#[derive(Clone, PartialEq, Eq)]
pub struct Lease {
    /// `http://127.0.0.1:<port>/s/<lease>`: hand it to the player only.
    pub url: String,
    /// The lease secret itself, used to revoke it.
    pub id: String,
    pub file_name: String,
    pub length: u64,
}

impl fmt::Debug for Lease {
    // The URL and id are capabilities; keep them out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lease")
            .field("file_name", &self.file_name)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

type Pending = Arc<Mutex<HashMap<u64, Sender<Result<Value, StreamError>>>>>;

struct Running {
    child: OwnedChild,
    stdin: ChildStdin,
    port: u16,
    pending: Pending,
}

impl Running {
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Asks the sidecar to quit, waits up to the grace period, then kills its tree. The child is killed in every
    /// case, so the return value only tells the caller whether the request was delivered and the wait completed.
    fn stop(mut self) -> bool {
        let asked = writeln!(self.stdin, "{}", json!({ "id": 0, "cmd": "shutdown" }))
            .and_then(|()| self.stdin.flush())
            .is_ok();
        drop(self.stdin);
        let reaped = self.child.wait_then_kill(QUIT_GRACE).is_ok();
        fail_all(&self.pending, StreamError::Exited);
        asked && reaped
    }
}

struct Inner {
    running: Option<Running>,
    leases: HashSet<String>,
    /// Opens in flight: the sidecar is in use before the first lease exists.
    opening: usize,
    idle_since: Instant,
}

impl Inner {
    fn idle_for(&self, limit: Duration) -> bool {
        self.leases.is_empty() && self.opening == 0 && self.idle_since.elapsed() >= limit
    }
}

/// The supervisor. Cheap to create; it starts nothing.
pub struct StreamServer {
    binary: PathBuf,
    cache_dir: PathBuf,
    limits: ClientLimits,
    inner: Arc<Mutex<Inner>>,
    next_id: AtomicU64,
    /// Held while the reaper thread runs; dropping it with the supervisor wakes and ends the reaper.
    reaper_stop: Mutex<Option<Sender<()>>>,
}

impl StreamServer {
    /// `binary` is the staged sidecar (absolute path), `cache_dir` an app-private directory it writes into. The
    /// sidecar clears that directory when it starts and when it exits.
    pub fn new(binary: PathBuf, cache_dir: PathBuf, limits: ClientLimits) -> Self {
        Self {
            binary,
            cache_dir,
            limits,
            inner: Arc::new(Mutex::new(Inner {
                running: None,
                leases: HashSet::new(),
                opening: 0,
                idle_since: Instant::now(),
            })),
            next_id: AtomicU64::new(1),
            reaper_stop: Mutex::new(None),
        }
    }

    /// Opens one file of a torrent for streaming, starting the sidecar if it is not running. `file_idx` `None`
    /// takes the largest file. Blocks until the torrent's metadata is known (up to about three minutes).
    pub fn lease(
        &self,
        info_hash: &str,
        file_idx: Option<u32>,
        trackers: &[String],
    ) -> Result<Lease, StreamError> {
        let hash = info_hash.to_ascii_lowercase();
        if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StreamError::Invalid(
                "info hash must be 40 hex characters".into(),
            ));
        }
        let request =
            json!({ "cmd": "open", "infoHash": hash, "fileIdx": file_idx, "trackers": trackers });
        locked(&self.inner).opening += 1;
        let opened = self.open(request);
        let mut inner = locked(&self.inner);
        inner.opening -= 1;
        inner.idle_since = Instant::now();
        if let Ok(lease) = &opened {
            inner.leases.insert(lease.id.clone());
        }
        opened
    }

    fn open(&self, request: Value) -> Result<Lease, StreamError> {
        let (ok, port) = self.call(request, self.limits.open_timeout, true)?;
        let id = ok
            .get("lease")
            .and_then(Value::as_str)
            .filter(|l| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| StreamError::Failed {
                code: "bad_answer".into(),
                message: "no lease in the answer".into(),
            })?
            .to_owned();
        let lease = Lease {
            url: format!("http://127.0.0.1:{port}/s/{id}"),
            file_name: ok
                .get("fileName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            length: ok.get("length").and_then(Value::as_u64).unwrap_or(0),
            id,
        };
        Ok(lease)
    }

    /// Gives a lease back. The last lease of a torrent cancels its transfer and deletes its files. Returns whether
    /// the sidecar confirmed the revoke; `false` when the lease was already unknown or the sidecar did not confirm.
    pub fn revoke(&self, lease: &Lease) -> bool {
        let known = {
            let mut inner = locked(&self.inner);
            let known = inner.leases.remove(&lease.id);
            if inner.leases.is_empty() {
                inner.idle_since = Instant::now();
            }
            known
        };
        known
            && self
                .call(
                    json!({ "cmd": "revoke", "lease": lease.id }),
                    REVOKE_TIMEOUT,
                    false,
                )
                .is_ok()
    }

    /// Stops the sidecar now. Every lease becomes invalid.
    pub fn shutdown(&self) {
        let running = {
            let mut inner = locked(&self.inner);
            inner.leases.clear();
            inner.running.take()
        };
        if let Some(r) = running {
            // The stop outcome is not needed here: the child is killed whether or not the request got through.
            r.stop();
        }
    }

    pub fn is_running(&self) -> bool {
        locked(&self.inner)
            .running
            .as_mut()
            .is_some_and(Running::alive)
    }

    pub fn active_leases(&self) -> usize {
        locked(&self.inner).leases.len()
    }

    /// The sidecar's process id, for whole-tree measurements.
    pub fn pid(&self) -> Option<u32> {
        locked(&self.inner).running.as_ref().map(|r| r.child.id())
    }

    /// Sends one request and waits for its answer. Returns the answer and the HTTP port.
    fn call(
        &self,
        mut request: Value,
        timeout: Duration,
        start: bool,
    ) -> Result<(Value, u16), StreamError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        request["id"] = json!(id);
        let (tx, rx) = mpsc::channel();
        let port = {
            let mut inner = locked(&self.inner);
            let alive = inner.running.as_mut().is_some_and(Running::alive);
            if !alive {
                if let Some(dead) = inner.running.take() {
                    dead.stop();
                }
                if !start {
                    return Err(StreamError::Exited);
                }
                inner.running = Some(self.spawn()?);
                inner.leases.clear();
            }
            let Some(running) = inner.running.as_mut() else {
                return Err(StreamError::Exited);
            };
            locked(&running.pending).insert(id, tx);
            if let Err(e) = write_json_line_flush(&mut running.stdin, &request, MAX_LINE) {
                locked(&running.pending).remove(&id);
                return Err(match e {
                    FrameError::TooLarge { .. } => StreamError::Invalid("request too large".into()),
                    _ => StreamError::Exited,
                });
            }
            running.port
        };
        // The lock is not held while waiting: opening one torrent never blocks a revoke of another.
        match rx.recv_timeout(timeout) {
            Ok(Ok(v)) => Ok((v, port)),
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Err(StreamError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(StreamError::Exited),
        }
    }

    fn spawn(&self) -> Result<Running, StreamError> {
        if !self.binary.is_absolute() || !self.binary.is_file() {
            return Err(StreamError::Launch(
                "binary is not an existing absolute path".into(),
            ));
        }
        self.ensure_reaper()?;
        std::fs::create_dir_all(&self.cache_dir).map_err(|e| StreamError::Launch(e.to_string()))?;
        let mut command = OwnedCommand::new(&self.binary);
        command
            .command_mut()
            .args(arguments(&self.cache_dir, self.limits.cache_limit_bytes))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command.kill_on_parent_exit(true);
        let mut child = command
            .spawn()
            .map_err(|e| StreamError::Launch(e.to_string()))?;
        let stdin = child
            .take_stdin()
            .ok_or_else(|| StreamError::Launch("no stdin".into()))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| StreamError::Launch("no stdout".into()))?;
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (ready_tx, ready_rx) = mpsc::channel::<u16>();
        let reader_pending = pending.clone();
        thread::Builder::new()
            .name("rightkit-stream-reader".into())
            .spawn(move || read_answers(stdout, ready_tx, reader_pending))
            .map_err(|e| StreamError::Launch(e.to_string()))?;
        match ready_rx.recv_timeout(READY_TIMEOUT) {
            Ok(port) => Ok(Running {
                child,
                stdin,
                port,
                pending,
            }),
            Err(_) => {
                let detail = match child.terminate_tree() {
                    Ok(_) => "not ready in time".to_owned(),
                    Err(e) => {
                        format!("not ready in time; the sidecar tree could not be killed: {e}")
                    }
                };
                Err(StreamError::Launch(detail))
            }
        }
    }

    /// Starts the idle reaper the first time a sidecar starts. Its failure to start is an error for that start,
    /// not a silent loss of idle shutdown.
    fn ensure_reaper(&self) -> Result<(), StreamError> {
        let mut stop = locked(&self.reaper_stop);
        if stop.is_none() {
            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            let weak = Arc::downgrade(&self.inner);
            let idle_stop = self.limits.idle_stop;
            thread::Builder::new()
                .name("rightkit-stream-reaper".into())
                .spawn(move || reaper(weak, stop_rx, idle_stop))
                .map_err(|e| StreamError::Launch(e.to_string()))?;
            *stop = Some(stop_tx);
        }
        Ok(())
    }
}

impl Drop for StreamServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The sidecar's command line.
fn arguments(cache_dir: &Path, cache_limit_bytes: Option<u64>) -> Vec<OsString> {
    let mut arguments = vec!["--cache-dir".into(), cache_dir.into()];
    if let Some(limit) = cache_limit_bytes {
        arguments.push("--cache-limit-bytes".into());
        arguments.push(limit.to_string().into());
    }
    arguments
}

/// Locks a mutex, reading through poison. The state behind these locks is kept consistent between operations, so a
/// panic elsewhere does not leave it half-written.
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hands an answer to its waiter. A waiter that already gave up (its timeout passed) has nobody left to reach, so
/// `false` is the normal outcome for a late answer; no other state depends on it.
fn deliver<T>(tx: &Sender<T>, value: T) -> bool {
    tx.send(value).is_ok()
}

fn fail_all(pending: &Pending, error: StreamError) {
    for (_, tx) in locked(pending).drain() {
        deliver(&tx, Err(error.clone()));
    }
}

/// One answer line from the sidecar.
#[derive(Debug, PartialEq)]
enum Answer {
    Ready(u16),
    Reply(u64, Result<Value, StreamError>),
    Ignore,
}

fn parse_answer(v: &Value) -> Answer {
    if v.get("ready").and_then(Value::as_bool) == Some(true) {
        return match v.get("port").and_then(Value::as_u64) {
            Some(p) if (1..=u16::MAX as u64).contains(&p) => Answer::Ready(p as u16),
            _ => Answer::Ignore,
        };
    }
    let Some(id) = v.get("id").and_then(Value::as_u64) else {
        return Answer::Ignore;
    };
    if let Some(ok) = v.get("ok") {
        return Answer::Reply(id, Ok(ok.clone()));
    }
    let err = v.get("error");
    let text = |k: &str| {
        err.and_then(|e| e.get(k))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned()
    };
    Answer::Reply(
        id,
        Err(StreamError::Failed {
            code: text("code"),
            message: text("message"),
        }),
    )
}

fn read_answers(stdout: impl std::io::Read, ready: Sender<u16>, pending: Pending) {
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    loop {
        let answer = match read_json_line::<_, Value>(&mut reader, &mut buffer, MAX_LINE) {
            Ok(Some(value)) => parse_answer(&value),
            // Not one JSON frame within the bound: it is dropped and the next line starts clean.
            Err(FrameError::Json(_) | FrameError::TooLarge { .. }) => continue,
            Ok(None) | Err(_) => break,
        };
        match answer {
            Answer::Ready(port) => {
                deliver(&ready, port);
            }
            Answer::Reply(id, result) => {
                if let Some(tx) = locked(&pending).remove(&id) {
                    deliver(&tx, result);
                }
            }
            Answer::Ignore => {}
        }
    }
    fail_all(&pending, StreamError::Exited);
}

fn reaper(inner: Weak<Mutex<Inner>>, stop: Receiver<()>, idle_stop: Duration) {
    loop {
        match stop.recv_timeout(REAPER_PERIOD) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
        let Some(inner) = inner.upgrade() else { return };
        let idle = {
            let mut guard = locked(&inner);
            let due = guard.running.is_some() && guard.idle_for(idle_stop);
            if due {
                guard.running.take()
            } else {
                None
            }
        };
        if let Some(r) = idle {
            r.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ClientLimits {
        ClientLimits {
            cache_limit_bytes: Some(1 << 30),
            idle_stop: Duration::from_secs(600),
            open_timeout: Duration::from_secs(200),
        }
    }

    // rk-test: pure
    #[test]
    fn the_limit_is_passed_only_when_set() {
        let dir = Path::new("cache");
        assert_eq!(arguments(dir, None), ["--cache-dir", "cache"]);
        assert_eq!(
            arguments(dir, Some(5)),
            ["--cache-dir", "cache", "--cache-limit-bytes", "5"]
        );
    }

    // rk-test: pure
    #[test]
    fn an_open_in_flight_is_not_idle() {
        let mut inner = Inner {
            running: None,
            leases: HashSet::new(),
            opening: 1,
            idle_since: Instant::now(),
        };
        assert!(!inner.idle_for(Duration::ZERO));
        inner.opening = 0;
        assert!(inner.idle_for(Duration::ZERO));
        inner.leases.insert("held".into());
        assert!(!inner.idle_for(Duration::ZERO));
    }

    // rk-test: pure
    #[test]
    fn a_failed_open_leaves_nothing_in_flight() {
        let dir = std::env::temp_dir().join("rk-stream-test-failed-open");
        let server = StreamServer::new(dir.join("missing-stream-server"), dir, limits());
        assert!(server.lease(&"a".repeat(40), None, &[]).is_err());
        assert_eq!(locked(&server.inner).opening, 0);
    }

    // rk-test: pure
    #[test]
    fn answers_are_parsed() {
        assert_eq!(
            parse_answer(&json!({"ready":true,"port":4123})),
            Answer::Ready(4123)
        );
        assert_eq!(
            parse_answer(&json!({"ready":true,"port":0})),
            Answer::Ignore
        );
        assert_eq!(
            parse_answer(&json!({"ready":true,"port":70000})),
            Answer::Ignore
        );
        assert_eq!(
            parse_answer(&json!({"id":3,"ok":{"lease":"x"}})),
            Answer::Reply(3, Ok(json!({"lease":"x"})))
        );
        assert_eq!(
            parse_answer(&json!({"id":4,"error":{"code":"open_failed","message":"no"}})),
            Answer::Reply(
                4,
                Err(StreamError::Failed {
                    code: "open_failed".into(),
                    message: "no".into()
                })
            )
        );
        assert_eq!(parse_answer(&json!("garbage")), Answer::Ignore);
    }

    // rk-test: pure
    #[test]
    fn nothing_starts_until_a_lease_and_bad_hashes_never_start_it() {
        let dir = std::env::temp_dir().join("rk-stream-test-none");
        let binary = dir.join("missing-stream-server");
        let server = StreamServer::new(binary, dir, limits());
        assert!(!server.is_running());
        assert!(matches!(
            server.lease("abc", None, &[]),
            Err(StreamError::Invalid(_))
        ));
        assert!(!server.is_running());
        assert!(matches!(
            server.lease(&"a".repeat(40), None, &[]),
            Err(StreamError::Launch(_))
        ));
    }

    // rk-test: pure
    #[test]
    fn lease_debug_hides_the_capability() {
        let lease = Lease {
            url: "http://127.0.0.1:1/s/secret".into(),
            id: "secret".into(),
            file_name: "a.mkv".into(),
            length: 1,
        };
        assert!(!format!("{lease:?}").contains("secret"));
    }
}
