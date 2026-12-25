//! The supervisor of the sidecar process and the lease calls made to it.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rightkit_child_process::{OwnedChild, OwnedCommand};
use rightkit_sidecar::{read_json_line, FrameError};
use serde_json::{json, Value};

use crate::MAX_LINE;

const READY_TIMEOUT: Duration = Duration::from_secs(20);
const REVOKE_TIMEOUT: Duration = Duration::from_secs(10);
const QUIT_GRACE: Duration = Duration::from_secs(3);
const REAPER_PERIOD: Duration = Duration::from_secs(15);
/// Unreadable lines in a row after which the sidecar is taken to be broken.
const MAX_BAD_LINES: u32 = 8;
const QUIT: &[u8] = b"{\"id\":0,\"cmd\":\"shutdown\"}\n";

/// The limits the application chooses for its sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientLimits {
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
    /// The sidecar answered with an error. `code` is for the app (`open_failed`, `open_timeout`, …); `message` is the
    /// sidecar's own words, which is also all this error displays.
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
            StreamError::Failed { message, .. } => f.write_str(message),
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

/// The requests waiting for an answer. `None` once the sidecar's answers have ended: nothing may be sent any more.
type Pending = Arc<Mutex<Option<HashMap<u64, Sender<Result<Value, StreamError>>>>>>;

/// What a request needs of a running sidecar.
#[derive(Clone)]
struct Link {
    generation: u64,
    port: u16,
    /// Lines for the writer thread: no caller ever waits on the sidecar's stdin.
    lines: Sender<Vec<u8>>,
    pending: Pending,
}

struct Running {
    child: OwnedChild,
    link: Link,
}

impl Running {
    fn alive(&mut self) -> bool {
        locked(&self.link.pending).is_some() && matches!(self.child.try_wait(), Ok(None))
    }

    /// Asks the sidecar to quit, waits up to the grace period, then kills its tree.
    fn stop(self) {
        let Running { mut child, link } = self;
        // Queued, not written here: a sidecar that has stopped reading is freed by the kill.
        deliver(&link.lines, QUIT.to_vec());
        if let Err(e) = child.wait_then_kill(QUIT_GRACE) {
            eprintln!("rightkit-stream-server: the sidecar was not stopped: {e}");
        }
        // Dropping the senders tells every waiter that the sidecar is gone.
        locked(&link.pending).take();
    }
}

struct Inner {
    running: Option<Running>,
    leases: HashSet<String>,
    /// Opens in flight: the sidecar is in use before the first lease exists.
    opening: usize,
    idle_since: Instant,
    /// Something may still be served that no lease stands for: stop as soon as nothing else is held.
    doubtful: bool,
    /// Counts shutdowns, so that a sidecar that was starting during one is not kept.
    shutdowns: u64,
}

impl Inner {
    fn unused_for(&self, idle_stop: Duration) -> bool {
        self.leases.is_empty()
            && self.opening == 0
            && (self.doubtful || self.idle_since.elapsed() >= idle_stop)
    }

    /// The sidecar, when it is time to stop it. Stop it after the lock is given back.
    fn take_unused(&mut self, idle_stop: Duration) -> Option<Running> {
        if self.unused_for(idle_stop) {
            self.running.take()
        } else {
            None
        }
    }
}

/// The supervisor. Cheap to create; it starts nothing.
pub struct StreamServer {
    binary: PathBuf,
    cache_dir: PathBuf,
    limits: ClientLimits,
    /// Never held while a sidecar starts or is written to.
    inner: Arc<Mutex<Inner>>,
    /// Held by the one caller that is starting a sidecar.
    starting: Mutex<()>,
    next_id: AtomicU64,
    /// Held while the reaper thread runs; dropping it with the supervisor wakes and ends the reaper.
    reaper_stop: Mutex<Option<Sender<()>>>,
}

impl StreamServer {
    /// `binary` is the staged sidecar (absolute path), `cache_dir` an app-private directory it writes into.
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
                doubtful: false,
                shutdowns: 0,
            })),
            starting: Mutex::new(()),
            next_id: AtomicU64::new(1),
            reaper_stop: Mutex::new(None),
        }
    }

    /// Opens one file of a torrent for streaming, starting the sidecar if it is not running. `file_idx` `None`
    /// takes the largest file. Blocks for the start and then up to [`ClientLimits::open_timeout`].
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
        let (opened, unused) = {
            let mut inner = locked(&self.inner);
            inner.opening -= 1;
            inner.idle_since = Instant::now();
            let opened = opened.and_then(|(lease, generation)| {
                let current = inner.running.as_ref().map(|r| r.link.generation);
                if current != Some(generation) {
                    return Err(StreamError::Exited);
                }
                inner.leases.insert(lease.id.clone());
                Ok(lease)
            });
            // No answer, or one without a lease: the sidecar may be serving what nobody holds.
            if matches!(&opened, Err(StreamError::Timeout))
                || matches!(&opened, Err(StreamError::Failed { code, .. }) if code == "bad_answer")
            {
                inner.doubtful = true;
            }
            let unused = inner
                .doubtful
                .then(|| inner.take_unused(self.limits.idle_stop));
            (opened, unused.flatten())
        };
        if let Some(running) = unused {
            running.stop();
        }
        opened
    }

    /// The lease, and which sidecar granted it.
    fn open(&self, request: Value) -> Result<(Lease, u64), StreamError> {
        let link = self.connect()?;
        let ok = self.ask(&link, request, self.limits.open_timeout)?;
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
            url: format!("http://127.0.0.1:{}/s/{id}", link.port),
            file_name: ok
                .get("fileName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            length: ok.get("length").and_then(Value::as_u64).unwrap_or(0),
            id,
        };
        Ok((lease, link.generation))
    }

    /// Gives a lease back. Returns whether the sidecar confirmed it; `false` when the lease was already unknown or two
    /// tries went unconfirmed. An unconfirmed lease may still be served, so the sidecar is stopped as soon as no other
    /// lease is held.
    pub fn revoke(&self, lease: &Lease) -> bool {
        let known = {
            let mut inner = locked(&self.inner);
            let known = inner.leases.remove(&lease.id);
            if inner.leases.is_empty() {
                inner.idle_since = Instant::now();
            }
            known
        };
        if !known {
            return false;
        }
        let revoke = || {
            self.link().is_some_and(|link| {
                let request = json!({ "cmd": "revoke", "lease": lease.id });
                self.ask(&link, request, REVOKE_TIMEOUT).is_ok()
            })
        };
        let confirmed = revoke() || revoke();
        if !confirmed {
            let unused = {
                let mut inner = locked(&self.inner);
                inner.doubtful = true;
                inner.take_unused(self.limits.idle_stop)
            };
            if let Some(running) = unused {
                running.stop();
            }
        }
        confirmed
    }

    /// Stops the sidecar now. Every lease becomes invalid. Does not wait for a sidecar that is still starting: that
    /// one is stopped when it is ready.
    pub fn shutdown(&self) {
        let running = {
            let mut inner = locked(&self.inner);
            inner.shutdowns += 1;
            inner.leases.clear();
            inner.running.take()
        };
        if let Some(r) = running {
            r.stop();
        }
    }

    pub fn is_running(&self) -> bool {
        locked(&self.inner)
            .running
            .as_mut()
            .is_some_and(Running::alive)
    }

    /// Whether what a lease names is still served: `false` once it was revoked or its sidecar stopped. Cheap; a player
    /// asks it when its reads fail.
    pub fn is_live(&self, lease: &Lease) -> bool {
        let mut inner = locked(&self.inner);
        inner.leases.contains(&lease.id) && inner.running.as_mut().is_some_and(Running::alive)
    }

    pub fn active_leases(&self) -> usize {
        locked(&self.inner).leases.len()
    }

    /// The sidecar's process id, for whole-tree measurements.
    pub fn pid(&self) -> Option<u32> {
        locked(&self.inner).running.as_ref().map(|r| r.child.id())
    }

    /// The running sidecar, if there is one that can still answer. A dead one is cleared away.
    fn link(&self) -> Option<Link> {
        let dead = {
            let mut inner = locked(&self.inner);
            if let Some(running) = inner.running.as_mut() {
                if running.alive() {
                    return Some(running.link.clone());
                }
            }
            inner.leases.clear();
            inner.running.take()
        };
        if let Some(running) = dead {
            running.stop();
        }
        None
    }

    /// As [`Self::link`], starting a sidecar when there is none.
    fn connect(&self) -> Result<Link, StreamError> {
        // Read before waiting for a start: a shutdown from here on means this caller starts nothing.
        let shutdowns = locked(&self.inner).shutdowns;
        if let Some(link) = self.link() {
            return Ok(link);
        }
        let _starting = locked(&self.starting);
        if let Some(link) = self.link() {
            return Ok(link);
        }
        if locked(&self.inner).shutdowns != shutdowns {
            return Err(StreamError::Exited);
        }
        let mut running = self.spawn()?;
        let mut inner = locked(&self.inner);
        if inner.shutdowns != shutdowns || !running.alive() {
            drop(inner);
            running.stop();
            return Err(StreamError::Exited);
        }
        inner.doubtful = false;
        let link = running.link.clone();
        inner.running = Some(running);
        Ok(link)
    }

    /// Queues one request and waits for its answer.
    fn ask(
        &self,
        link: &Link,
        mut request: Value,
        timeout: Duration,
    ) -> Result<Value, StreamError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        request["id"] = json!(id);
        let mut line =
            serde_json::to_vec(&request).map_err(|e| StreamError::Invalid(e.to_string()))?;
        if line.len() >= MAX_LINE {
            return Err(StreamError::Invalid("request too large".into()));
        }
        line.push(b'\n');
        let (tx, rx) = mpsc::channel();
        locked(&link.pending)
            .as_mut()
            .ok_or(StreamError::Exited)?
            .insert(id, tx);
        let answer = if deliver(&link.lines, line) {
            match rx.recv_timeout(timeout) {
                Ok(answer) => answer,
                Err(RecvTimeoutError::Timeout) => Err(StreamError::Timeout),
                Err(RecvTimeoutError::Disconnected) => Err(StreamError::Exited),
            }
        } else {
            Err(StreamError::Exited)
        };
        if let Some(waiting) = locked(&link.pending).as_mut() {
            waiting.remove(&id);
        }
        answer
    }

    fn spawn(&self) -> Result<Running, StreamError> {
        if !self.binary.is_absolute() || !self.binary.is_file() {
            return Err(StreamError::Launch(
                "binary is not an existing absolute path".into(),
            ));
        }
        self.ensure_reaper()?;
        let launch = |e: std::io::Error| StreamError::Launch(e.to_string());
        std::fs::create_dir_all(&self.cache_dir).map_err(launch)?;
        let mut command = OwnedCommand::new(&self.binary);
        command
            .command_mut()
            .arg("--cache-dir")
            .arg(&self.cache_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command.kill_on_parent_exit(true);
        let mut child = command.spawn().map_err(launch)?;
        let mut stdin = child
            .take_stdin()
            .ok_or_else(|| StreamError::Launch("no stdin".into()))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| StreamError::Launch("no stdout".into()))?;
        let generation = self.next_id.fetch_add(1, Ordering::Relaxed);
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let (lines, queued) = mpsc::channel::<Vec<u8>>();
        let (ready_tx, ready_rx) = mpsc::channel::<u16>();
        let (inner, waiting) = (Arc::downgrade(&self.inner), pending.clone());
        thread::Builder::new()
            .name("rightkit-stream-writer".into())
            .spawn(move || {
                for line in queued {
                    if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                        retire(&inner, generation, &waiting);
                        break;
                    }
                }
            })
            .map_err(launch)?;
        let (inner, waiting) = (Arc::downgrade(&self.inner), pending.clone());
        thread::Builder::new()
            .name("rightkit-stream-reader".into())
            .spawn(move || {
                read_answers(stdout, ready_tx, &waiting);
                retire(&inner, generation, &waiting);
            })
            .map_err(launch)?;
        match ready_rx.recv_timeout(READY_TIMEOUT) {
            Ok(port) => Ok(Running {
                child,
                link: Link {
                    generation,
                    port,
                    lines,
                    pending,
                },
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

/// Locks a mutex, reading through poison. The state behind these locks is kept consistent between operations, so a
/// panic elsewhere does not leave it half-written.
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends to a thread or a waiter. One that is already gone leaves nothing to do; no other state depends on it.
fn deliver<T>(tx: &Sender<T>, value: T) -> bool {
    tx.send(value).is_ok()
}

/// A sidecar whose pipes ended cannot be used again, whether or not its process is still there: its waiters are told,
/// its tree is stopped, and the next lease starts a fresh one.
fn retire(inner: &Weak<Mutex<Inner>>, generation: u64, pending: &Pending) {
    locked(pending).take();
    let Some(inner) = inner.upgrade() else { return };
    let gone = {
        let mut guard = locked(&inner);
        if guard
            .running
            .as_ref()
            .is_some_and(|r| r.link.generation == generation)
        {
            guard.leases.clear();
            guard.running.take()
        } else {
            None
        }
    };
    if let Some(running) = gone {
        running.stop();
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

fn read_answers(stdout: impl std::io::Read, ready: Sender<u16>, pending: &Pending) {
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    let mut bad = 0;
    loop {
        let answer = match read_json_line::<_, Value>(&mut reader, &mut buffer, MAX_LINE) {
            Ok(Some(value)) => {
                bad = 0;
                parse_answer(&value)
            }
            // Not one frame of JSON within the bound: it is dropped and the next line starts clean.
            Err(
                FrameError::Json(_) | FrameError::TooLarge { .. } | FrameError::InvalidUtf8 { .. },
            ) if bad < MAX_BAD_LINES => {
                bad += 1;
                continue;
            }
            // Closed, unreadable, a line with no end, or too many bad lines in a row.
            Ok(None) | Err(_) => break,
        };
        match answer {
            Answer::Ready(port) => {
                deliver(&ready, port);
            }
            Answer::Reply(id, result) => {
                if let Some(tx) = locked(pending).as_mut().and_then(|w| w.remove(&id)) {
                    deliver(&tx, result);
                }
            }
            Answer::Ignore => {}
        }
    }
}

fn reaper(inner: Weak<Mutex<Inner>>, stop: Receiver<()>, idle_stop: Duration) {
    loop {
        match stop.recv_timeout(REAPER_PERIOD) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
        let Some(inner) = inner.upgrade() else { return };
        let idle = locked(&inner).take_unused(idle_stop);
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
            idle_stop: Duration::from_secs(600),
            open_timeout: Duration::from_secs(200),
        }
    }

    // rk-test: pure
    #[test]
    fn an_open_in_flight_is_not_idle_and_doubt_waits_for_the_last_lease() {
        let mut inner = Inner {
            running: None,
            leases: HashSet::new(),
            opening: 1,
            idle_since: Instant::now(),
            doubtful: false,
            shutdowns: 0,
        };
        assert!(!inner.unused_for(Duration::ZERO));
        inner.opening = 0;
        assert!(inner.unused_for(Duration::ZERO));
        let long = Duration::from_secs(600);
        assert!(!inner.unused_for(long));
        inner.doubtful = true;
        assert!(inner.unused_for(long));
        inner.leases.insert("held".into());
        assert!(!inner.unused_for(long));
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
    fn a_bad_line_is_skipped_and_the_end_of_output_ends_the_reader() {
        let (tx, rx) = mpsc::channel();
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::from([(7, tx)]))));
        let mut output = b"\xff\xfe\n{not json\n".to_vec();
        output.extend(vec![b'a'; MAX_LINE + 1]);
        output.extend(b"\n{\"id\":7,\"ok\":{}}\n");
        let (ready, _ready) = mpsc::channel();
        read_answers(output.as_slice(), ready, &pending);
        assert_eq!(rx.try_recv(), Ok(Ok(json!({}))));
    }

    // rk-test: pure
    #[test]
    fn too_many_bad_lines_in_a_row_end_the_reader() {
        let (tx, rx) = mpsc::channel();
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::from([(7, tx)]))));
        let mut output = b"x\n".repeat(MAX_BAD_LINES as usize + 1);
        output.extend(b"{\"id\":7,\"ok\":{}}\n");
        let (ready, _ready) = mpsc::channel();
        read_answers(output.as_slice(), ready, &pending);
        assert!(rx.try_recv().is_err());
    }

    // rk-test: pure
    #[test]
    fn an_error_displays_its_message_and_keeps_its_code_apart() {
        let error = StreamError::Failed {
            code: "open_failed".into(),
            message: "no peers".into(),
        };
        assert_eq!(error.to_string(), "no peers");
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
