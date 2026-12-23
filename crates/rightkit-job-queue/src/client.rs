use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rightkit_child_process::{OwnedChild, OwnedCommand, ReapOutcome, WaitOutcome};
use rightkit_sidecar::{read_json_line_or_oversized, FrameError, Incoming, ReadLimits};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::error::{ErrorOrigin, JobError, JobResult, DELIVERY_UNKNOWN};
use crate::wire::{finite_frame_limit, DEFAULT_FRAME_LIMIT};

type OnEvent = Box<dyn Fn(&Value) + Send>;

/// One progress event of a call as the engine framed it: the request `id` the
/// frame carries, and its `event` payload. A host that needs the whole frame
/// (`{"id", "event"}`) rebuilds it from these two fields.
#[derive(Debug, Clone, Copy)]
pub struct EventFrame<'a> {
    pub id: u64,
    pub event: &'a Value,
}

/// Progress callback that also receives the request id of each event. Runs on
/// the calling thread, like the payload-only callback it complements.
pub type OnEventFrame = Box<dyn for<'a> Fn(&EventFrame<'a>) + Send>;

/// A call's time budget when it is not one absolute deadline: the call fails with `timeout` when
/// the engine has sent no event *tagged with this call's request id* for `idle`, or (when set) when
/// `max_total` has passed since the request was sent. Only events correlated to the call count as
/// progress: unsolicited events, and events of other requests, never extend it. Use it for a call
/// that is long by design and reports progress; the default for every other call stays one
/// absolute deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressDeadline {
    /// Longest silence tolerated between progress events (and before the first one).
    pub idle: Duration,
    /// Optional absolute cap on the whole call.
    pub max_total: Option<Duration>,
}

impl ProgressDeadline {
    pub fn new(idle: Duration) -> Self {
        Self {
            idle,
            max_total: None,
        }
    }
    pub fn with_max_total(mut self, max_total: Duration) -> Self {
        self.max_total = Some(max_total);
        self
    }
}

/// Internal: how long a call may wait.
#[derive(Clone, Copy)]
pub(crate) struct Budget {
    absolute: Option<Duration>,
    idle: Option<Duration>,
}

impl Budget {
    pub(crate) fn absolute(timeout: Option<Duration>) -> Self {
        Self {
            absolute: timeout,
            idle: None,
        }
    }
    fn progress(p: ProgressDeadline) -> Self {
        Self {
            absolute: p.max_total,
            idle: Some(p.idle),
        }
    }
}

/// What a request carries as `params`.
enum Outbound<'a> {
    /// A value this crate serializes into the frame.
    Value(Value),
    /// The caller's pre-serialized JSON, spliced in as is.
    Raw(&'a [u8]),
}

/// Check that `raw` is exactly one JSON value on one line, without building it: `IgnoredAny`
/// validates the syntax (and, through `from_slice`, that nothing but whitespace follows) without
/// materialising strings. The parser's own error is dropped: it must never be able to quote the
/// bytes.
fn validate_raw_params(raw: &[u8]) -> Result<(), &'static str> {
    if raw.is_empty() {
        return Err("raw params are empty");
    }
    if raw.iter().any(|b| matches!(b, b'\n' | b'\r')) {
        return Err("raw params contain a line break");
    }
    serde_json::from_slice::<serde::de::IgnoredAny>(raw)
        .map(|_| ())
        .map_err(|_| "raw params are not a single JSON value")
}

/// One `request` frame with `raw` spliced in as `params`, in a buffer allocated at its final
/// size (so no reallocation can leave an unwiped copy of `raw` behind).
fn encode_raw_request(
    id: u64,
    method: &str,
    raw: &[u8],
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let method_json = serde_json::to_vec(method).map_err(|e| e.to_string())?;
    let head = format!(r#"{{"type":"request","id":{id},"method":"#);
    const PARAMS: &[u8] = br#","params":"#;
    let payload = head.len() + method_json.len() + PARAMS.len() + raw.len() + 1;
    if payload > limit {
        return Err(format!(
            "request of {payload} bytes exceeds the {limit}-byte frame limit"
        ));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(payload + 1));
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(&method_json);
    out.extend_from_slice(PARAMS);
    out.extend_from_slice(raw);
    out.extend_from_slice(b"}\n");
    Ok(out)
}

/// Counts the bytes serde_json would write, so the frame buffer can be allocated at its final
/// size.
struct CountingWriter(usize);

impl std::io::Write for CountingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The request frame for a `Value` payload; field order matches `encode_raw_request`.
#[derive(serde::Serialize)]
struct RequestFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: u64,
    method: &'a str,
    params: &'a Value,
}

/// One `request` frame for `params`, serialized straight into a buffer allocated at its final
/// size: no intermediate encoder buffer, no clone of `params` and no reallocation can leave an
/// unwiped copy of the frame behind. RAII wipes the buffer on drop, including unwind.
/// The size is counted in a first pass over `params`.
fn encode_value_request(
    id: u64,
    method: &str,
    params: &Value,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let frame = RequestFrame {
        kind: "request",
        id,
        method,
        params,
    };
    let mut counter = CountingWriter(0);
    serde_json::to_writer(&mut counter, &frame).map_err(|e| e.to_string())?;
    let payload = counter.0;
    if payload > limit {
        return Err(format!(
            "request of {payload} bytes exceeds the {limit}-byte frame limit"
        ));
    }
    let mut out = Zeroizing::new(Vec::with_capacity(payload + 1));
    serde_json::to_writer(&mut *out, &frame).map_err(|e| e.to_string())?;
    out.push(b'\n');
    Ok(out)
}

/// What the reader thread hands a waiting caller. Callbacks run on the
/// caller's own thread, never on the reader and never under a lock.
enum Msg {
    Event(u64, Value),
    Done(JobResult<Value>),
}
struct Pending {
    tx: Sender<Msg>,
    wants_events: bool,
}
type PendingMap = Arc<Mutex<HashMap<u64, Pending>>>;

/// Engine contract version a shell requires, checked against the hello frame's
/// `contract_version`. Matching is by JSON text, so `1u32` and `"1"` both accept
/// an engine that advertises the integer `1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractRequirement(String);

impl ContractRequirement {
    fn accepts(&self, hello: &Value) -> bool {
        match &hello["contract_version"] {
            Value::Number(n) => n.to_string() == self.0,
            Value::String(s) => *s == self.0,
            _ => false,
        }
    }
}

impl From<u32> for ContractRequirement {
    fn from(version: u32) -> Self {
        Self(version.to_string())
    }
}

impl From<&str> for ContractRequirement {
    fn from(version: &str) -> Self {
        Self(version.to_string())
    }
}

impl From<String> for ContractRequirement {
    fn from(version: String) -> Self {
        Self(version)
    }
}

/// Code given to an engine error reply that carries no `code`, unless the host
/// sets another with [`ClientOptions::with_fallback_error_code`].
const ENGINE_ERROR: &str = "engine_error";
/// Message of an engine error reply that carries no usable message.
const NO_DETAIL: &str = "engine reported failure without detail";

/// A stdout line the engine sent that is not a JSON frame. The reader drops it
/// and resynchronises on the next line; a sink sees it first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError {
    /// The malformed line, lossily decoded, without its terminator.
    pub line: String,
    /// Why it was rejected.
    pub message: String,
}

/// Host callback for [`ProtocolError`]s. Runs on the connection's reader
/// thread, so keep it quick (push to a channel, do not block).
#[derive(Clone)]
pub struct ProtocolErrorSink(Arc<dyn Fn(&ProtocolError) + Send + Sync>);

impl ProtocolErrorSink {
    pub fn new(f: impl Fn(&ProtocolError) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
    fn report(&self, error: &ProtocolError) {
        (self.0)(error)
    }
}

impl std::fmt::Debug for ProtocolErrorSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProtocolErrorSink")
    }
}

/// Connection tuning for [`EngineClient::connect_opts`].
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// How long to wait for the engine's hello frame.
    pub hello_timeout: Duration,
    /// Largest frame accepted in either direction (bounded to `MAX_FRAME_LIMIT`). A larger *response* answers
    /// the call it belongs to with `frame_too_large` instead of ending the session.
    pub frame_limit: usize,
    /// When set, a hello frame that does not advertise this contract version
    /// fails the connect with `contract_version_mismatch`.
    pub contract_version: Option<ContractRequirement>,
    /// Code for an engine error reply that has none. Default `engine_error`.
    pub fallback_error_code: String,
    /// Receives each malformed stdout line. Default: dropped silently.
    pub protocol_error_sink: Option<ProtocolErrorSink>,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            hello_timeout: DEFAULT_HELLO_TIMEOUT,
            frame_limit: DEFAULT_FRAME_LIMIT,
            contract_version: None,
            fallback_error_code: ENGINE_ERROR.to_string(),
            protocol_error_sink: None,
        }
    }
}

impl ClientOptions {
    /// Refuse an engine whose hello frame does not advertise `version`.
    pub fn require_contract_version(mut self, version: impl Into<ContractRequirement>) -> Self {
        self.contract_version = Some(version.into());
        self
    }
    /// Code for an engine error reply that carries none.
    pub fn with_fallback_error_code(mut self, code: impl Into<String>) -> Self {
        self.fallback_error_code = code.into();
        self
    }
    /// Receives each malformed stdout line instead of dropping it silently.
    pub fn with_protocol_error_sink(
        mut self,
        f: impl Fn(&ProtocolError) + Send + Sync + 'static,
    ) -> Self {
        self.protocol_error_sink = Some(ProtocolErrorSink::new(f));
        self
    }
}

/// Reader-thread signal: set once the engine's stdout has ended.
#[derive(Default)]
struct Closed {
    flag: Mutex<bool>,
    cv: Condvar,
}

/// One frame for the writer thread and the channel its write result goes back on.
/// Ownership retains RAII wiping through enqueue, send failure, queue destruction & unwind.
type WriteRequest = (Zeroizing<Vec<u8>>, Sender<std::io::Result<()>>);
type Subscribers = Arc<Mutex<Vec<Sender<Value>>>>;

/// State shared with the reader thread and the bounded-shutdown helper.
struct Core {
    frame_limit: usize,
    closed: Arc<Closed>,
    subscribers: Subscribers,
    /// Frames go to a dedicated writer thread so a full pipe to a wedged engine
    /// blocks that thread, never a caller that has a deadline.
    writes: Mutex<Sender<WriteRequest>>,
    pending: PendingMap,
    next_id: AtomicU64,
    child: Mutex<Option<OwnedChild>>,
    /// Dropped (after `exit` is recorded) once the child has been waited. Declared after
    /// `child` so a client dropped with its child still attached reaps before releasing.
    release: Mutex<Option<Box<dyn Send>>>,
    exit: Mutex<ChildExit>,
    exit_cv: Condvar,
    /// Bound, in milliseconds, on the kill of a child whose request write stalled.
    kill_bound_ms: AtomicU64,
    /// Set before the child is killed for a stalled request write, so whoever observes the exit
    /// can tell it from a plain EOF.
    stalled_write: std::sync::atomic::AtomicBool,
}

/// What is known about the engine process an [`EngineClient`] owns.
///
/// `reaped` means the process was waited: it is neither running nor a zombie. Do not use
/// `kill -0 <pid>` (or any signal-0 probe) to decide that a child of this process is gone:
/// an exited child that has not been waited is a zombie and still answers it. Read this
/// record, [`EngineClient::is_reaped`] or `ShutdownReport` from
/// `EngineSupervisor::shutdown_detailed` instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChildExit {
    /// Process id of the attached engine; `None` when no process was ever attached.
    pub pid: Option<u32>,
    /// True once the process has been waited (reaped).
    pub reaped: bool,
    /// True when the tree had to be killed rather than leaving by itself.
    pub killed: bool,
    /// Exit status when the wait observed one.
    pub status: Option<std::process::ExitStatus>,
}

/// Shell-side client for an engine speaking the stdio contract. Multiplexes
/// concurrent calls; events of a call stream to its callback (on the calling
/// thread) before it returns. Restart/health policy stays with
/// `rightkit-child-process`; this only talks frames.
pub struct EngineClient {
    core: Arc<Core>,
    hello: Value,
}

/// How long a stalled request write waits for the owned child to be reaped after it is killed,
/// unless [`EngineClient::set_kill_bound`] says otherwise.
pub const DEFAULT_KILL_BOUND: Duration = Duration::from_secs(2);

/// How long `spawn`/`connect` wait for the engine's hello frame by default.
pub const DEFAULT_HELLO_TIMEOUT: Duration = Duration::from_secs(30);

impl EngineClient {
    /// Connect over an existing duplex; reads the engine's hello frame first
    /// (waiting at most [`DEFAULT_HELLO_TIMEOUT`]).
    pub fn connect(
        reader: impl BufRead + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> JobResult<Self> {
        Self::connect_with(reader, writer, DEFAULT_HELLO_TIMEOUT)
    }

    /// As [`Self::connect`] with an explicit hello timeout; expiry returns a
    /// `hello_timeout` error.
    pub fn connect_with(
        reader: impl BufRead + Send + 'static,
        writer: impl Write + Send + 'static,
        hello_timeout: Duration,
    ) -> JobResult<Self> {
        Self::connect_opts(
            reader,
            writer,
            ClientOptions {
                hello_timeout,
                ..ClientOptions::default()
            },
        )
    }

    /// As [`Self::connect`] with explicit [`ClientOptions`].
    pub fn connect_opts(
        reader: impl BufRead + Send + 'static,
        writer: impl Write + Send + 'static,
        options: ClientOptions,
    ) -> JobResult<Self> {
        let ClientOptions {
            hello_timeout,
            frame_limit,
            contract_version,
            fallback_error_code,
            protocol_error_sink,
        } = options;
        let frame_limit = finite_frame_limit(frame_limit);
        let mut reader = reader;
        let pending: PendingMap = Arc::default();
        let map = Arc::clone(&pending);
        let closed: Arc<Closed> = Arc::default();
        let closed_signal = Arc::clone(&closed);
        let subscribers: Subscribers = Arc::default();
        let subs = Arc::clone(&subscribers);
        let (hello_tx, hello_rx) = channel::<JobResult<Value>>();
        let required = contract_version;
        let fallback = fallback_error_code;
        let sink = protocol_error_sink;
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let limits = ReadLimits::default();
            // Whatever ends this thread, mark the connection closed and release
            // every waiter and subscriber.
            struct OnExit(Arc<Closed>, PendingMap, Subscribers);
            impl Drop for OnExit {
                fn drop(&mut self) {
                    for (_, p) in self.1.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                        let _ = p.tx.send(Msg::Done(Err(JobError::supervisor(
                            "engine_exited",
                            "engine closed the connection",
                        ))));
                    }
                    self.2.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    *self.0.flag.lock().unwrap_or_else(|e| e.into_inner()) = true;
                    self.0.cv.notify_all();
                }
            }
            let _on_exit = OnExit(closed_signal, Arc::clone(&map), subs.clone());
            // An engine can write stray lines on its stdout before hello (a native library's
            // loading chatter); after hello the reader already drops them. Report and skip lines
            // that are not frames until the hello deadline; a well-formed frame that is not hello
            // is still a protocol error.
            let hello_deadline = Instant::now() + hello_timeout;
            let first = loop {
                let r = read_json_line_or_oversized::<_, Value>(
                    &mut reader,
                    &mut buf,
                    frame_limit,
                    limits,
                );
                let stray = match &r {
                    Ok(Some(Incoming::Frame(v))) => !v.is_object(),
                    Err(FrameError::Json(_) | FrameError::InvalidUtf8 { .. }) => true,
                    _ => false,
                };
                if !stray || Instant::now() >= hello_deadline {
                    break r;
                }
                let note = match &r {
                    Err(e) => e.to_string(),
                    _ => "not a frame (not a JSON object)".to_string(),
                };
                if let Some(sink) = &sink {
                    sink.report(&ProtocolError {
                        line: String::from_utf8_lossy(&buf).into_owned(),
                        message: format!("ignored before hello: {note}"),
                    });
                }
            };
            let hello = match first {
                Ok(Some(Incoming::Frame(h))) if h["type"] == "hello" => match &required {
                    Some(req) if !req.accepts(&h) => {
                        Err(JobError::contract_mismatch(&h["contract_version"], &req.0))
                    }
                    _ => Ok(h),
                },
                Ok(Some(Incoming::Frame(_))) => Err(JobError::supervisor(
                    "engine_protocol",
                    "first frame was not hello",
                )),
                Ok(Some(Incoming::Oversized(_))) => Err(JobError::supervisor(
                    "engine_protocol",
                    "hello frame exceeded the frame limit",
                )),
                Ok(None) => Err(JobError::supervisor(
                    "engine_exited",
                    "engine closed before hello",
                )),
                Err(e) => {
                    report_protocol(&sink, &buf, &e);
                    Err(JobError::supervisor("engine_protocol", e.to_string()))
                }
            };
            let ok = hello.is_ok();
            let _ = hello_tx.send(hello);
            if !ok {
                return;
            }
            loop {
                match read_json_line_or_oversized::<_, Value>(
                    &mut reader,
                    &mut buf,
                    frame_limit,
                    limits,
                ) {
                    Ok(Some(Incoming::Frame(v))) => dispatch(&map, &subs, &v, &fallback),
                    Ok(Some(Incoming::Oversized(over))) => {
                        // Answer the call this frame belongs to; the child is healthy.
                        if let Some(id) = over.id() {
                            let removed = map.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                            if let Some(p) = removed {
                                let _ = p.tx.send(Msg::Done(Err(JobError::supervisor(
                                    "frame_too_large",
                                    format!("engine frame of {} bytes exceeded the {frame_limit}-byte limit", over.bytes),
                                ))));
                            }
                        }
                    }
                    Ok(None) | Err(FrameError::Io(_)) => break,
                    // Malformed line: the reader resynchronises on the next frame.
                    Err(e) => report_protocol(&sink, &buf, &e),
                }
            }
        });
        let hello = match hello_rx.recv_timeout(hello_timeout) {
            Ok(r) => r?,
            Err(_) => {
                return Err(JobError::supervisor(
                    "hello_timeout",
                    format!("engine sent no hello within {hello_timeout:?}"),
                ));
            }
        };
        let (wtx, wrx) = channel::<WriteRequest>();
        let mut writer = writer;
        std::thread::spawn(move || {
            for (bytes, reply) in wrx {
                let r = writer.write_all(&bytes).and_then(|_| writer.flush());
                // Drop wipes secret-bearing frames before acknowledging write completion.
                drop(bytes);
                let _ = reply.send(r);
            }
        });
        Ok(Self {
            core: Arc::new(Core {
                frame_limit,
                closed,
                subscribers,
                writes: Mutex::new(wtx),
                pending,
                next_id: AtomicU64::new(1),
                child: Mutex::new(None),
                release: Mutex::new(None),
                exit: Mutex::new(ChildExit::default()),
                exit_cv: Condvar::new(),
                kill_bound_ms: AtomicU64::new(DEFAULT_KILL_BOUND.as_millis() as u64),
                stalled_write: std::sync::atomic::AtomicBool::new(false),
            }),
            hello,
        })
    }

    /// Unsolicited events (`{"type":"event","event":..}` frames with no `id`,
    /// e.g. HeardRight's `recording_level` keyed by `session_id`). Each frame is
    /// delivered whole so correlation fields survive. The receiver ends when the
    /// connection does.
    pub fn subscribe(&self) -> Receiver<Value> {
        let (tx, rx) = channel();
        if !self.is_closed() {
            self.core
                .subscribers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(tx);
        }
        rx
    }

    /// True once the engine's stdout has ended (exit, crash, or pipe error).
    pub fn is_closed(&self) -> bool {
        *self
            .core
            .closed
            .flag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Block until the connection ends or `timeout` passes; true if it ended.
    pub fn wait_closed(&self, timeout: Duration) -> bool {
        let g = self
            .core
            .closed
            .flag
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (g, _) = self
            .core
            .closed
            .cv
            .wait_timeout_while(g, timeout, |closed| !*closed)
            .unwrap_or_else(|e| e.into_inner());
        *g
    }

    /// Take ownership of the engine process so shutdown/kill/reap act on it.
    pub fn attach_child(&self, child: OwnedChild) {
        self.core.exit.lock().unwrap_or_else(|e| e.into_inner()).pid = Some(child.id());
        *self.core.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    }

    /// As [`Self::attach_child`]; `release` is dropped once the child has been waited.
    pub(crate) fn attach_child_with(&self, child: OwnedChild, release: Box<dyn Send>) {
        *self.core.release.lock().unwrap_or_else(|e| e.into_inner()) = Some(release);
        self.attach_child(child);
    }

    /// The attached engine process's state: pid, whether it was waited, whether it was
    /// killed, and its exit status when observed. See [`ChildExit`] for why this, and not
    /// `kill -0`, is the liveness check for a child of this process.
    pub fn child_exit(&self) -> ChildExit {
        *self.core.exit.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Exit status of the attached engine once it was waited and a status was observed.
    pub fn exit_status(&self) -> Option<std::process::ExitStatus> {
        self.child_exit().status
    }

    /// True when no process is attached or the attached one has been waited (not a zombie).
    pub fn is_reaped(&self) -> bool {
        let e = self.child_exit();
        e.pid.is_none() || e.reaped
    }

    /// Block until the attached engine has been waited or `timeout` passes; true when
    /// [`Self::is_reaped`]. Returns at once when no process is attached.
    pub fn wait_reaped(&self, timeout: Duration) -> bool {
        let g = self.core.exit.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _) = self
            .core
            .exit_cv
            .wait_timeout_while(g, timeout, |e| e.pid.is_some() && !e.reaped)
            .unwrap_or_else(|e| e.into_inner());
        g.pid.is_none() || g.reaped
    }

    /// Bound the kill of an owned child whose request write stalled (default
    /// `DEFAULT_KILL_BOUND`). The supervisor sets it to its `shutdown_grace`.
    pub fn set_kill_bound(&self, bound: Duration) {
        self.core.kill_bound_ms.store(
            bound.as_millis().min(u64::MAX as u128) as u64,
            Ordering::Relaxed,
        );
    }

    /// PID of the attached engine process, if any.
    pub fn child_id(&self) -> Option<u32> {
        self.core
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(OwnedChild::id)
    }

    /// Kill the attached engine tree now and wait at most `bound` for the OS to
    /// report it. Returns the exit status when observed. Used to recover from a
    /// wedged engine; the connection then closes and waiters are released.
    /// True once a stalled request write made this client kill its engine.
    pub fn write_stalled(&self) -> bool {
        self.core.stalled_write.load(Ordering::SeqCst)
    }

    pub fn kill(&self, bound: Duration) -> Option<std::process::ExitStatus> {
        let mut child = self
            .core
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        let status = match child.terminate_tree_bounded(bound) {
            Ok(ReapOutcome::Exited(status)) => Some(status),
            _ => None,
        };
        self.core.retire(child, status, true);
        status
    }

    /// Collect the engine's exit: wait up to `patience` for it to leave on its
    /// own, then kill the tree. Returns the exit status when observed.
    pub fn reap(&self, patience: Duration) -> Option<std::process::ExitStatus> {
        let mut child = self
            .core
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        if let Ok(Some(status)) = child.wait_timeout(patience) {
            self.core.retire(child, Some(status), false);
            return Some(status);
        }
        let status = match child.terminate_tree_bounded(patience) {
            Ok(ReapOutcome::Exited(status)) => Some(status),
            _ => None,
        };
        self.core.retire(child, status, true);
        status
    }

    /// Spawn an engine child (stdin/stdout are piped here) and connect, waiting
    /// at most [`DEFAULT_HELLO_TIMEOUT`] for hello.
    pub fn spawn(cmd: OwnedCommand) -> JobResult<Self> {
        Self::spawn_with(cmd, DEFAULT_HELLO_TIMEOUT)
    }

    /// As [`Self::spawn`]; if no hello arrives within `hello_timeout` the child
    /// is killed and a `hello_timeout` error returned.
    pub fn spawn_with(mut cmd: OwnedCommand, hello_timeout: Duration) -> JobResult<Self> {
        use std::process::Stdio;
        cmd.command_mut()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = cmd.spawn()?;
        let stdin = child
            .take_stdin()
            .ok_or_else(|| JobError::supervisor("io", "no child stdin"))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| JobError::supervisor("io", "no child stdout"))?;
        match Self::connect_with(BufReader::new(stdout), stdin, hello_timeout) {
            Ok(client) => {
                *client.core.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                Ok(client)
            }
            Err(e) => {
                let _ = child.terminate_tree();
                Err(e)
            }
        }
    }

    pub fn hello(&self) -> &Value {
        &self.hello
    }

    pub fn call(&self, method: &str, params: Value) -> JobResult<Value> {
        self.core.call(method, params, None, None)
    }

    pub fn call_with_events(
        &self,
        method: &str,
        params: Value,
        on_event: Option<OnEvent>,
    ) -> JobResult<Value> {
        self.core
            .call(method, params, frame_callback(on_event), None)
    }

    /// As [`Self::call_with_events`], with each event's request id.
    pub fn call_with_frames(
        &self,
        method: &str,
        params: Value,
        on_frame: Option<OnEventFrame>,
    ) -> JobResult<Value> {
        self.core.call(method, params, on_frame, None)
    }

    /// As [`Self::call_with_events`] but gives up after `timeout` with a
    /// `timeout` error (the engine may still finish the work; its late reply is
    /// dropped). The deadline covers waiting for the reply, not
    pub fn call_timeout(
        &self,
        method: &str,
        params: Value,
        on_event: Option<OnEvent>,
        timeout: Duration,
    ) -> JobResult<Value> {
        self.core
            .call(method, params, frame_callback(on_event), Some(timeout))
    }

    /// As [`Self::call_timeout`], with each event's request id.
    pub fn call_timeout_frames(
        &self,
        method: &str,
        params: Value,
        on_frame: Option<OnEventFrame>,
        timeout: Duration,
    ) -> JobResult<Value> {
        self.core.call(method, params, on_frame, Some(timeout))
    }

    /// As [`Self::call_timeout_frames`], with a [`ProgressDeadline`] instead of one absolute
    /// timeout. `on_frame` still receives each event; the call's own events keep it alive.
    pub fn call_progress_frames(
        &self,
        method: &str,
        params: Value,
        on_frame: Option<OnEventFrame>,
        deadline: ProgressDeadline,
    ) -> JobResult<Value> {
        self.core
            .call_budget(method, params, on_frame, Budget::progress(deadline))
    }

    /// As [`Self::call_timeout`], but the request's `params` are the caller's own, already
    /// serialized JSON bytes, spliced into the outbound frame as they are. The bytes are never
    /// parsed into a `serde_json::Value` (which would leave a copy this crate cannot wipe): they
    /// are only checked, in place, to be exactly one JSON value with no line break, and refused
    /// with `bad_input` before anything is written when they are not. The only copy this crate
    /// makes is the outbound frame buffer, held in `zeroize::Zeroizing` from allocation through
    /// queue ownership. It is wiped after writing or write failure, on rejected enqueue or queue
    /// destruction, & during unwind. It is allocated at its final size & never reallocates.
    /// Caller timeout does not cancel queued or blocked writes: this buffer stays live until its
    /// writer completes or releases it, which can outlast this call. Keep `params_json` in a
    /// `zeroize::Zeroizing` buffer to wipe the caller's side too. What the engine does with the
    /// bytes it reads is out of scope.
    ///
    /// No progress events are delivered; the reply, its errors, the `timeout` and the stalled-write
    /// handling (`DELIVERY_UNKNOWN`) are those of [`Self::call_timeout`].
    pub fn call_timeout_raw(
        &self,
        method: &str,
        params_json: &[u8],
        timeout: Duration,
    ) -> JobResult<Value> {
        self.core.call_wire(
            method,
            Outbound::Raw(params_json),
            None,
            Budget::absolute(Some(timeout)),
        )
    }

    /// Ask the engine to stop, then terminate an owned child that outlives
    /// `grace`. Bounded regardless of engine behaviour: the shutdown request is
    /// sent and awaited on a helper thread for at most `grace` (a hung engine
    /// never replies, and a full pipe can block the write), then an owned child
    /// gets SIGTERM and, after another `grace`, is killed. Worst case about
    /// `2 * grace`. Killing the child also unblocks the helper.
    pub fn shutdown(&self, grace: Duration) {
        let _ = self.shutdown_detailed(grace);
    }

    /// As [`Self::shutdown`], returning what became of the process. Returns only after the
    /// process has been waited, within about `2 * grace` when this call owns the child, or
    /// within `3 * grace + 500 ms` when another path (a monitor reaping it) already owns
    /// it and is itself bounded. [`ChildExit::reaped`] is false only if that bound passed.
    pub fn shutdown_detailed(&self, grace: Duration) -> ChildExit {
        self.shutdown_detailed_with(grace, grace)
    }

    /// As [`Self::shutdown_detailed`], but the wait for the engine's reply to the shutdown request
    /// is `request_timeout` (a hung engine costs that, then the kill steps cost `grace` each), so a
    /// host can bound the first wait apart from the kill steps. `request_timeout == grace` is
    /// [`Self::shutdown_detailed`]. A zero `request_timeout` sends the request and moves straight
    /// on to the kill steps.
    pub fn shutdown_detailed_with(&self, request_timeout: Duration, grace: Duration) -> ChildExit {
        let core = Arc::clone(&self.core);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(core.call("shutdown", json!({}), None, Some(request_timeout)));
        });
        let _ = rx.recv_timeout(request_timeout);
        let taken = self
            .core
            .child
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match taken {
            Some(mut c) => match c.wait_or_kill(grace) {
                Ok(WaitOutcome::Exited(status)) => self.core.retire(c, Some(status), false),
                Ok(WaitOutcome::Terminated(status)) => self.core.retire(c, Some(status), true),
                Err(_) => self.core.retire(c, None, true),
            },
            None => {
                self.wait_reaped(grace * 3 + Duration::from_millis(500));
            }
        }
        self.child_exit()
    }
}

impl Core {
    /// Record how `child` ended and release the owner's token. The child is confirmed gone only
    /// when a status was observed (`status`, or a `try_wait` now): then it is dropped and recorded
    /// `reaped`. Otherwise the kill went out but the OS has not reported the exit within the
    /// caller's bound; the child moves to a reaper thread, the record says `reaped: false` (so
    /// `shutdown_detailed` reports `Unconfirmed`) and the token is held until that thread has
    /// waited it. A stuck process never blocks the caller and is never reported gone.
    fn retire(
        self: &Arc<Self>,
        mut child: OwnedChild,
        status: Option<std::process::ExitStatus>,
        killed: bool,
    ) {
        let status = status.or_else(|| child.try_wait().ok().flatten());
        if status.is_some() {
            drop(child);
            self.finish_exit(status, killed);
            return;
        }
        {
            let mut e = self.exit.lock().unwrap_or_else(|e| e.into_inner());
            e.killed = killed;
        }
        let core = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("rightkit-jobs-reaper".into())
            .spawn(move || {
                let status = loop {
                    match child.wait_timeout(Duration::from_millis(250)) {
                        Ok(Some(status)) => break Some(status),
                        Ok(None) => {
                            // The kill may have been refused before; ask again, never wait unbounded here.
                            let _ = child.terminate_tree_bounded(Duration::from_millis(250));
                        }
                        // The wait itself failed: the exit is not observed, so it is not confirmed.
                        Err(_) => break None,
                    }
                };
                let confirmed = status.is_some();
                drop(child);
                core.finish_exit_with(status, killed, confirmed);
            });
        if spawned.is_err() {
            // No thread to hand it to: the child was moved into the closure that was never run, so
            // it is dropped (kill sent, bounded reap, background reaper) and the token is released.
            // The exit is not observed, so it is not confirmed (same as a wait error).
            self.finish_exit_with(None, killed, false);
        }
    }

    fn finish_exit(&self, status: Option<std::process::ExitStatus>, killed: bool) {
        self.finish_exit_with(status, killed, true);
    }

    /// Record the exit. With `confirmed == false` (the wait failed, no status seen) the record
    /// says `reaped: false` (so shutdown reports `Unconfirmed`) and the live token stays held, so
    /// the process keeps counting against the unreaped cap instead of being reported gone.
    fn finish_exit_with(
        &self,
        status: Option<std::process::ExitStatus>,
        killed: bool,
        confirmed: bool,
    ) {
        {
            let mut e = self.exit.lock().unwrap_or_else(|e| e.into_inner());
            e.reaped = confirmed;
            e.killed = killed;
            if e.status.is_none() {
                e.status = status;
            }
        }
        if confirmed {
            drop(
                self.release
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take(),
            );
        }
        self.exit_cv.notify_all();
    }

    fn call(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        on_event: Option<OnEventFrame>,
        timeout: Option<Duration>,
    ) -> JobResult<Value> {
        self.call_budget(method, params, on_event, Budget::absolute(timeout))
    }

    fn call_budget(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        on_event: Option<OnEventFrame>,
        budget: Budget,
    ) -> JobResult<Value> {
        self.call_wire(method, Outbound::Value(params), on_event, budget)
    }

    fn call_wire(
        self: &Arc<Self>,
        method: &str,
        outbound: Outbound<'_>,
        on_event: Option<OnEventFrame>,
        budget: Budget,
    ) -> JobResult<Value> {
        // Refused before an id is taken or anything is registered or written.
        if let Outbound::Raw(raw) = &outbound {
            if let Err(why) = validate_raw_params(raw) {
                return Err(JobError::supervisor("bad_input", why));
            }
        }
        let timeout = budget.absolute.or(budget.idle);
        let started = Instant::now();
        let mut deadline = timeout.map(|t| started + t);
        let hard_deadline = budget.absolute.map(|t| started + t);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id,
                Pending {
                    tx,
                    wants_events: on_event.is_some() || budget.idle.is_some(),
                },
            );
        let encoded = match outbound {
            Outbound::Value(params) => encode_value_request(id, method, &params, self.frame_limit),
            Outbound::Raw(raw) => encode_raw_request(id, method, raw, self.frame_limit),
        };
        let bytes = match encoded {
            Ok(bytes) => bytes,
            Err(why) => {
                // Local encode/oversize refusal: nothing was queued or written (zero bytes
                // reached the engine), so this is nonretryable validation (`bad_input`),
                // never `engine_write` — a shell must not restart/retry a request the
                // engine never saw. Attempted transport failures below stay distinct.
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                return Err(JobError::supervisor("bad_input", why));
            }
        };
        let (rtx, rrx) = channel();
        let queued = match self
            .writes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send((bytes, rtx))
        {
            Ok(()) => true,
            // SendError owns the RAII frame & wipes it when dropped here.
            Err(_) => false,
        };
        let written = if !queued {
            Err(JobError::supervisor("engine_write", "writer stopped"))
        } else {
            let r = match deadline {
                None => rrx.recv().map_err(|_| ()),
                Some(d) => rrx
                    .recv_timeout(d.saturating_duration_since(Instant::now()))
                    .map_err(|_| ()),
            };
            match r {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(JobError::from(e).with_origin(ErrorOrigin::Supervisor)),
                Err(()) => {
                    // Pipe full / engine not reading: kill the owned child so the blocked write
                    // fails and the writer thread exits. The kill and reap are bounded; a child
                    // the OS has not reported gone moves to the reaper (see `retire`). The
                    // request may have been partly or wholly delivered: say so.
                    let bound = Duration::from_millis(self.kill_bound_ms.load(Ordering::Relaxed));
                    self.stalled_write.store(true, Ordering::SeqCst);
                    let taken = self.child.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Some(mut c) = taken {
                        let status = match c.terminate_tree_bounded(bound) {
                            Ok(ReapOutcome::Exited(status)) => Some(status),
                            _ => None,
                        };
                        self.retire(c, status, true);
                    }
                    Err(JobError::supervisor(
                        DELIVERY_UNKNOWN,
                        format!(
                            "engine did not accept {method} within {:?}; whether it received the request is unknown",
                            timeout.unwrap_or_default()
                        ),
                    ))
                }
            }
        };
        if let Err(e) = written {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(e);
        }
        if let Some(idle) = budget.idle {
            // The wait for the reply starts a fresh silence window; the write is done.
            deadline = Some(soonest(Instant::now() + idle, hard_deadline));
        }
        loop {
            let msg = match deadline {
                None => rx
                    .recv()
                    .map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected),
                Some(d) => rx.recv_timeout(d.saturating_duration_since(Instant::now())),
            };
            match msg {
                Ok(Msg::Event(id, event)) => {
                    if let Some(idle) = budget.idle {
                        // Progress of this call (the reader only forwards events carrying its id).
                        deadline = Some(soonest(Instant::now() + idle, hard_deadline));
                    }
                    if let Some(cb) = &on_event {
                        cb(&EventFrame { id, event: &event });
                    }
                }
                Ok(Msg::Done(r)) => return r,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    self.pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id);
                    let message = match budget.idle {
                        Some(idle) if hard_deadline.is_none_or(|h| Instant::now() < h) => {
                            format!("engine sent no progress for {method} within {idle:?}")
                        }
                        _ => format!(
                            "engine did not answer {method} within {:?}",
                            budget.absolute.or(budget.idle).unwrap_or_default()
                        ),
                    };
                    return Err(JobError::supervisor("timeout", message));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(JobError::supervisor(
                        "engine_exited",
                        "engine closed the connection",
                    ));
                }
            }
        }
    }
}

fn soonest(a: Instant, b: Option<Instant>) -> Instant {
    b.map_or(a, |b| a.min(b))
}

/// Adapts a payload-only callback to the frame form every call runs.
pub(crate) fn frame_callback(on_event: Option<OnEvent>) -> Option<OnEventFrame> {
    on_event.map(|cb| -> OnEventFrame { Box::new(move |frame: &EventFrame<'_>| cb(frame.event)) })
}

/// One callback for a call that may have both a payload and a frame callback.
pub(crate) fn merge_event_callbacks(
    on_event: Option<OnEvent>,
    on_frame: Option<OnEventFrame>,
) -> Option<OnEventFrame> {
    match (on_event, on_frame) {
        (None, frame) => frame,
        (Some(cb), None) => frame_callback(Some(cb)),
        (Some(cb), Some(frame)) => Some(Box::new(move |f: &EventFrame<'_>| {
            cb(f.event);
            frame(f);
        })),
    }
}

/// Hands a malformed stdout line to the host's sink, if one is set. The line is
/// whatever the frame reader left buffered when it rejected the frame.
fn report_protocol(sink: &Option<ProtocolErrorSink>, buf: &[u8], err: &FrameError) {
    if let Some(sink) = sink {
        sink.report(&ProtocolError {
            line: String::from_utf8_lossy(buf).into_owned(),
            message: err.to_string(),
        });
    }
}

fn dispatch(map: &PendingMap, subs: &Subscribers, v: &Value, fallback_code: &str) {
    let Some(id) = v["id"].as_u64() else {
        if v["type"] == "event" {
            let mut list = subs.lock().unwrap_or_else(|e| e.into_inner());
            list.retain(|tx| tx.send(v.clone()).is_ok());
        }
        return;
    };
    // Never run user code (or block) while the pending map is locked.
    match v["type"].as_str() {
        Some("event") => {
            let tx = {
                let m = map.lock().unwrap_or_else(|e| e.into_inner());
                m.get(&id).filter(|p| p.wants_events).map(|p| p.tx.clone())
            };
            if let Some(tx) = tx {
                let _ = tx.send(Msg::Event(id, v["event"].clone()));
            }
        }
        Some("response") => {
            let removed = map.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            if let Some(p) = removed {
                let r = if v["ok"] == true {
                    Ok(v["result"].clone())
                } else {
                    // An error reply without a usable code or message still answers the call.
                    let code = v["error"]["code"]
                        .as_str()
                        .filter(|c| !c.is_empty())
                        .unwrap_or(fallback_code);
                    let message = v["error"]["message"]
                        .as_str()
                        .filter(|m| !m.is_empty())
                        .unwrap_or(NO_DETAIL);
                    let mut e = JobError::new(code, message);
                    e.retryable = v["error"]["retryable"].as_bool().unwrap_or(false);
                    // Optional structured details; absent/`null` keeps prior behavior.
                    if let Some(d) = v["error"].get("details").filter(|d| !d.is_null()) {
                        e = e.with_details(d.clone());
                    }
                    Err(e)
                };
                let _ = p.tx.send(Msg::Done(r));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod exit_record_tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn core() -> Arc<Core> {
        let (wtx, _wrx) = channel::<WriteRequest>();
        Arc::new(Core {
            frame_limit: 1024,
            closed: Arc::default(),
            subscribers: Arc::default(),
            writes: Mutex::new(wtx),
            pending: Arc::default(),
            next_id: AtomicU64::new(1),
            child: Mutex::new(None),
            release: Mutex::new(None),
            exit: Mutex::new(ChildExit::default()),
            exit_cv: Condvar::new(),
            kill_bound_ms: AtomicU64::new(100),
            stalled_write: std::sync::atomic::AtomicBool::new(false),
        })
    }

    struct Flag(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn a_failed_wait_is_recorded_unconfirmed_and_keeps_its_token() {
        let c = core();
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *c.release.lock().unwrap() = Some(Box::new(Flag(released.clone())));
        c.exit.lock().unwrap().pid = Some(4242);
        c.finish_exit_with(None, true, false);
        let e = c.exit.lock().unwrap();
        assert!(
            !e.reaped,
            "a wait that errored must not be recorded as reaped"
        );
        assert!(e.killed);
        drop(e);
        assert!(!released.load(std::sync::atomic::Ordering::SeqCst));

        c.finish_exit_with(None, true, true);
        assert!(c.exit.lock().unwrap().reaped);
        assert!(released.load(std::sync::atomic::Ordering::SeqCst));
    }
}

#[cfg(test)]
mod engine_contract_tests {
    #![cfg(feature = "contract")]
    use std::io::{BufReader, Cursor};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::*;
    use serde_json::{json, Value};

    /// Writes `out.txt` under the job scratch dir; `{"fail":"retry"}` pauses,
    /// `{"cancel":true}` cancels itself mid-run.
    struct Handler {
        scratch: PathBuf,
        runs: Arc<AtomicUsize>,
        store: Mutex<Option<Arc<JobStore>>>,
    }
    impl JobHandler for Handler {
        fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            ctl.progress("work", Some(0.5), None);
            if job.request["fail"] == "retry" && job.attempts == 1 {
                return Err(JobError::retryable("offline", "no network"));
            }
            if job.request["cancel"] == true {
                let s = self.store.lock().unwrap().clone().unwrap();
                s.cancel(ctl.job_id())?;
            }
            let dir = self.scratch.join(&job.job_id);
            std::fs::create_dir_all(&dir)?;
            let f = dir.join("out.txt");
            std::fs::write(&f, b"hello")?;
            ctl.add_artifact(&f, "text/plain")?;
            Ok(json!({"ok": true}))
        }
    }

    struct Env {
        _dir: tempfile::TempDir,
        runner: Arc<Runner>,
        runs: Arc<AtomicUsize>,
        scratch: PathBuf,
    }
    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(JobStore::open(dir.path().join("jobs.db")).unwrap());
        let runs = Arc::new(AtomicUsize::new(0));
        let scratch = dir.path().join("scratch");
        let h = Arc::new(Handler {
            scratch: scratch.clone(),
            runs: runs.clone(),
            store: Mutex::new(Some(store.clone())),
        });
        let runner = Arc::new(Runner::new(
            store,
            JobLocks::new(dir.path().join("locks")),
            h,
        ));
        Env {
            _dir: dir,
            runner,
            runs,
            scratch,
        }
    }
    fn new(rid: Option<&str>, request: Value) -> NewJob {
        NewJob {
            request_id: rid.map(Into::into),
            kind: "t".into(),
            request,
        }
    }

    #[test]
    fn dedup_recovery_artifacts_and_cancel() {
        let e = env();
        let store = e.runner.store().clone();
        let (a, d1) = store.submit(&new(Some("r1"), json!({}))).unwrap();
        let (b, d2) = store.submit(&new(Some("r1"), json!({}))).unwrap();
        assert!(!d1 && d2 && a.job_id == b.job_id, "request_id dedups");

        // Passive reads never run or revive anything.
        store.get(&a.job_id).unwrap();
        store.list(&ListFilter::default()).unwrap();
        assert_eq!(e.runner.recoverable_ids().unwrap(), vec![a.job_id.clone()]);
        assert_eq!(e.runs.load(Ordering::SeqCst), 0);

        // A live holder of the lock is not recoverable.
        let held = e.runner.locks().try_lock(&a.job_id).unwrap().unwrap();
        assert!(e.runner.recoverable_ids().unwrap().is_empty());
        assert!(matches!(
            e.runner.run(&a.job_id).unwrap(),
            RunOutcome::LockedElsewhere(_)
        ));
        drop(held);

        // Simulated crash: attempt began, never finished. Explicit resume completes once.
        store.begin_attempt(&a.job_id).unwrap();
        let outs = e.runner.resume_recoverable().unwrap();
        let RunOutcome::Finished(done) = &outs[0] else {
            panic!("{outs:?}")
        };
        assert_eq!(done.status, COMPLETE);
        assert_eq!(e.runs.load(Ordering::SeqCst), 1);
        assert!(e.runner.recoverable_ids().unwrap().is_empty());

        // Artifact carries sha256 (of "hello") and detects tampering.
        let art = store.artifacts(&a.job_id).unwrap().remove(0);
        assert_eq!(
            art.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert!(store.verify_artifact(&art).unwrap());
        std::fs::write(&art.path, b"HELLO").unwrap();
        assert!(!store.verify_artifact(&art).unwrap());
        assert!(store
            .events_after(&a.job_id, 0)
            .unwrap()
            .iter()
            .any(|e| e.stage == "complete"));

        // Retryable error pauses (recoverable); second attempt completes.
        let (p, _) = store.submit(&new(None, json!({"fail": "retry"}))).unwrap();
        assert!(matches!(
            e.runner.run(&p.job_id).unwrap(),
            RunOutcome::Paused(_)
        ));
        assert_eq!(e.runner.recoverable_ids().unwrap(), vec![p.job_id.clone()]);
        assert!(
            matches!(e.runner.run(&p.job_id).unwrap(), RunOutcome::Finished(j) if j.status == COMPLETE)
        );

        // Cancel during a run wins over completion.
        let (c, _) = store.submit(&new(None, json!({"cancel": true}))).unwrap();
        assert!(
            matches!(e.runner.run(&c.job_id).unwrap(), RunOutcome::Finished(j) if j.status == CANCELLED)
        );

        // Orphan scratch of a finished job is swept; live jobs keep theirs.
        assert!(e.scratch.join(&a.job_id).exists());
        let removed = e.runner.sweep_orphan_scratch(&e.scratch).unwrap();
        assert!(removed.contains(&a.job_id) && !e.scratch.join(&a.job_id).exists());
    }

    #[test]
    fn stdio_contract_streams_events_and_resyncs() {
        let e = env();
        let d = Arc::new(
            Dispatcher::new("test-engine", "1.0.0")
                .with(Arc::new(JobCommands::new(e.runner.clone()))),
        );
        let input = [
        "this is not json",
        r#"{"type":"request","id":1,"method":"ping"}"#,
        r#"{"type":"request","id":2,"method":"job.submit","params":{"kind":"t","request_id":"x","request":{},"run":true}}"#,
        r#"{"type":"request","id":3,"method":"job.status","params":{"request_id":"x"}}"#,
        r#"{"type":"request","id":4,"method":"nope"}"#,
        r#"{"type":"request","id":5,"method":"shutdown"}"#,
    ]
    .join("\n");
        let out = SharedBuf::default();
        serve(d, BufReader::new(Cursor::new(input)), out.clone(), false).unwrap();
        let frames: Vec<Value> = String::from_utf8(out.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(frames[0]["type"], "hello");
        assert_eq!(frames[0]["contract_version"], CONTRACT_VERSION);
        let resp = |id: u64| {
            frames
                .iter()
                .find(|f| f["type"] == "response" && f["id"] == id)
                .unwrap()
        };
        assert_eq!(
            resp(0)["error"]["code"],
            "bad_request",
            "bad frame answered, stream continues"
        );
        assert_eq!(resp(1)["result"]["pong"], true);
        assert_eq!(resp(2)["result"]["status"], COMPLETE);
        let pos = |pred: &dyn Fn(&Value) -> bool| frames.iter().position(pred).unwrap();
        let last_event = frames
            .iter()
            .rposition(|f| f["type"] == "event" && f["id"] == 2)
            .unwrap();
        assert!(
            last_event < pos(&|f| f["type"] == "response" && f["id"] == 2),
            "events precede response"
        );
        // Long requests run concurrently: id 3 may answer before id 2 finishes, but always answers.
        assert!(resp(3)["ok"] == true || resp(3)["error"]["code"] == "job_not_found");
        assert_eq!(
            e.runner.store().get_by_request("x").unwrap().status,
            COMPLETE
        );
        assert_eq!(resp(4)["error"]["code"], "unknown_method");
        assert_eq!(resp(5)["ok"], true);
    }

    #[cfg(feature = "supervisor")]
    #[test]
    fn client_roundtrip_over_pipes() {
        let e = env();
        let d = Arc::new(
            Dispatcher::new("test-engine", "1.0.0")
                .with(Arc::new(JobCommands::new(e.runner.clone()))),
        );
        let (req_r, req_w) = std::io::pipe().unwrap();
        let (res_r, res_w) = std::io::pipe().unwrap();
        let dd = d.clone();
        let server =
            std::thread::spawn(move || serve(dd, BufReader::new(req_r), res_w, false).unwrap());
        let client = EngineClient::connect(BufReader::new(res_r), req_w).unwrap();
        assert_eq!(client.hello()["engine"], "test-engine");
        let events = Arc::new(AtomicUsize::new(0));
        let ev = events.clone();
        let r = client
            .call_with_events(
                "job.submit",
                json!({"kind": "t", "run": true}),
                Some(Box::new(move |_| {
                    ev.fetch_add(1, Ordering::SeqCst);
                })),
            )
            .unwrap();
        assert_eq!(r["status"], COMPLETE);
        assert!(events.load(Ordering::SeqCst) >= 2);
        assert_eq!(
            client
                .call("job.result", json!({"job_id": r["job_id"]}))
                .unwrap()["artifacts"][0]["verified"],
            true
        );
        assert_eq!(
            client.call("job.nope", json!({})).unwrap_err().code,
            "unknown_method"
        );
        client.shutdown(std::time::Duration::from_secs(1));
        server.join().unwrap();
    }

    /// CLI: same dispatcher, request-id dedup, error envelope, stdin untouched.
    #[test]
    fn cli_roundtrip_dedups_and_wraps_errors() {
        let e = env();
        let d = Arc::new(
            Dispatcher::new("test-engine", "1.0.0")
                .with(Arc::new(JobCommands::new(e.runner.clone()))),
        );
        let run = |args: &[&str]| {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run_cli(
                &d,
                args.iter().map(|s| s.to_string()),
                &mut std::io::empty(),
                &mut out,
                &mut err,
            );
            (code, serde_json::from_slice::<Value>(&out).unwrap())
        };
        let (c1, a) = run(&[
            "job",
            "submit",
            "--input",
            r#"{"kind":"t"}"#,
            "--request-id",
            "q",
        ]);
        let (_, b) = run(&[
            "job",
            "submit",
            "--input",
            r#"{"kind":"t"}"#,
            "--request-id",
            "q",
        ]);
        assert_eq!(
            (c1, a["job_id"].clone(), b["deduplicated"].clone()),
            (0, b["job_id"].clone(), json!(true))
        );
        let (c, v) = run(&["job", "status", "missing"]);
        assert_eq!((c, v["error"]["code"].as_str()), (1, Some("job_not_found")));
        assert_eq!(run(&["bogus"]).0, 2);
    }

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for SharedBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// An event callback may call back into the client: callbacks run on the
    /// caller's thread, not under the pending-map lock or on the reader.
    #[cfg(feature = "supervisor")]
    #[test]
    fn event_callback_can_reenter_the_client() {
        let e = env();
        let d = Arc::new(
            Dispatcher::new("test-engine", "1.0.0")
                .with(Arc::new(JobCommands::new(e.runner.clone()))),
        );
        let (req_r, req_w) = std::io::pipe().unwrap();
        let (res_r, res_w) = std::io::pipe().unwrap();
        let dd = d.clone();
        let server =
            std::thread::spawn(move || serve(dd, BufReader::new(req_r), res_w, false).unwrap());
        let client = Arc::new(EngineClient::connect(BufReader::new(res_r), req_w).unwrap());
        let inner = client.clone();
        let pongs = Arc::new(AtomicUsize::new(0));
        let p = pongs.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let c2 = client.clone();
        std::thread::spawn(move || {
            let r = c2.call_with_events(
                "job.submit",
                json!({"kind": "t", "run": true}),
                Some(Box::new(move |_| {
                    if inner
                        .call_timeout("ping", json!({}), None, std::time::Duration::from_secs(5))
                        .is_ok()
                    {
                        p.fetch_add(1, Ordering::SeqCst);
                    }
                })),
            );
            tx.send(r).unwrap();
        });
        let r = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("re-entrant callback deadlocked")
            .unwrap();
        assert_eq!(r["status"], COMPLETE);
        assert!(
            pongs.load(Ordering::SeqCst) >= 2,
            "callback re-entered the client"
        );
        client.shutdown(std::time::Duration::from_secs(1));
        server.join().unwrap();
    }

    /// A real child that says hello, then never answers and ignores SIGTERM.
    #[cfg(all(unix, feature = "supervisor"))]
    #[test]
    fn shutdown_of_a_hung_engine_is_bounded_and_kills_the_child() {
        use rightkit_child_process::OwnedCommand;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let script = format!(
            r#"trap '' TERM; echo $$ > '{}'; echo '{{"type":"hello","engine":"hung","version":"0","contract_version":1}}'; while :; do sleep 1; done"#,
            pidfile.display()
        );
        let mut cmd = OwnedCommand::new("sh");
        cmd.command_mut().args(["-c", &script]);
        let client = EngineClient::spawn(cmd).unwrap();
        assert_eq!(client.hello()["engine"], "hung");
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let alive = |pid: i32| {
            std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        assert!(alive(pid));

        // A bounded call against the hung engine times out instead of hanging.
        let t = Instant::now();
        let err = client
            .call_timeout("job.status", json!({}), None, Duration::from_millis(200))
            .unwrap_err();
        assert_eq!(err.code, "timeout");
        assert!(t.elapsed() < Duration::from_secs(3));

        // Shutdown reaches the kill deadline even though the RPC never completes.
        let t = Instant::now();
        client.shutdown(Duration::from_millis(300));
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "shutdown took {:?}",
            t.elapsed()
        );
        let mut gone = false;
        for _ in 0..50 {
            if !alive(pid) {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(gone, "hung engine pid {pid} still alive after shutdown");
    }

    #[cfg(all(unix, feature = "supervisor"))]
    fn alive(pid: i32) -> bool {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// Real child that never sends hello: spawn gives up, kills it, typed error.
    #[cfg(all(unix, feature = "supervisor"))]
    #[test]
    fn spawn_bounds_the_hello_wait_and_kills_a_silent_child() {
        use rightkit_child_process::OwnedCommand;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let script = format!(
            "trap '' TERM; echo $$ > '{}'; while :; do sleep 1; done",
            pidfile.display()
        );
        let mut cmd = OwnedCommand::new("sh");
        cmd.command_mut().args(["-c", &script]);
        let t = Instant::now();
        let err = EngineClient::spawn_with(cmd, Duration::from_millis(400))
            .err()
            .expect("must fail");
        assert_eq!(err.code, "hello_timeout");
        assert!(t.elapsed() < Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        for _ in 0..50 {
            if !alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("silent engine {pid} survived");
    }

    /// Real child that says hello but never reads stdin: a request bigger than the
    /// pipe buffer blocks the write; call_timeout must fail and kill the child.
    #[cfg(all(unix, feature = "supervisor"))]
    #[test]
    fn call_timeout_covers_a_write_blocked_on_a_full_pipe() {
        use rightkit_child_process::OwnedCommand;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let script = format!(
            r#"echo $$ > '{}'; echo '{{"type":"hello","engine":"deaf","version":"0","contract_version":1}}'; while :; do sleep 1; done"#,
            pidfile.display()
        );
        let mut cmd = OwnedCommand::new("sh");
        cmd.command_mut().args(["-c", &script]);
        let client = EngineClient::spawn(cmd).unwrap();
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let big = "x".repeat(900_000); // under the frame limit, far over the pipe buffer
        let t = Instant::now();
        let err = client
            .call_timeout(
                "job.submit",
                json!({"blob": big}),
                None,
                Duration::from_millis(400),
            )
            .unwrap_err();
        assert_eq!(err.code, "delivery_unknown");
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "took {:?}",
            t.elapsed()
        );
        for _ in 0..50 {
            if !alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("deaf engine {pid} survived");
    }

    /// Frame callbacks receive the request id each event was tagged with, so two
    /// calls on one connection stay apart.
    #[cfg(feature = "supervisor")]
    #[test]
    fn call_with_frames_delivers_each_requests_id() {
        let e = env();
        let d = Arc::new(
            Dispatcher::new("test-engine", "1.0.0")
                .with(Arc::new(JobCommands::new(e.runner.clone()))),
        );
        let (req_r, req_w) = std::io::pipe().unwrap();
        let (res_r, res_w) = std::io::pipe().unwrap();
        let dd = d.clone();
        let server =
            std::thread::spawn(move || serve(dd, BufReader::new(req_r), res_w, false).unwrap());
        let client = EngineClient::connect(BufReader::new(res_r), req_w).unwrap();
        let call = |client: &EngineClient| -> Vec<u64> {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let sink = seen.clone();
            let r = client
                .call_with_frames(
                    "job.submit",
                    json!({"kind": "t", "run": true}),
                    Some(Box::new(move |f: &EventFrame<'_>| {
                        sink.lock().unwrap().push(f.id)
                    })),
                )
                .unwrap();
            assert_eq!(r["status"], COMPLETE);
            let ids = seen.lock().unwrap().clone();
            ids
        };
        let first = call(&client);
        let second = call(&client);
        assert!(
            first.len() >= 2 && first.iter().all(|id| *id == first[0]),
            "{first:?}"
        );
        assert!(
            second.len() >= 2 && second.iter().all(|id| *id == second[0]),
            "{second:?}"
        );
        assert_ne!(first[0], second[0]);
        client.shutdown(std::time::Duration::from_secs(1));
        server.join().unwrap();
    }

    /// The hello gate runs before any call: a mismatch is a typed error; an
    /// integer or its text matches; a hello without the field cannot satisfy it.
    #[cfg(feature = "supervisor")]
    #[test]
    fn hello_gate_refuses_a_mismatched_contract_version() {
        let hello =
        b"{\"type\":\"hello\",\"engine\":\"fixture\",\"version\":\"1.0\",\"contract_version\":1}\n";
        let connect = |opts: ClientOptions| {
            EngineClient::connect_opts(Cursor::new(hello.to_vec()), Vec::<u8>::new(), opts)
        };
        let err = connect(ClientOptions::default().require_contract_version(2u32))
            .err()
            .expect("a mismatched contract_version must fail the connect");
        assert_eq!(err.code, CONTRACT_VERSION_MISMATCH);
        assert!(!err.retryable);
        assert!(err.message.contains("requires 2"), "{}", err.message);
        assert!(connect(ClientOptions::default().require_contract_version(1u32)).is_ok());
        assert!(connect(ClientOptions::default().require_contract_version("1")).is_ok());

        let bare = b"{\"type\":\"hello\",\"engine\":\"fixture\"}\n";
        let connect_bare = |opts: ClientOptions| {
            EngineClient::connect_opts(Cursor::new(bare.to_vec()), Vec::<u8>::new(), opts)
        };
        let err = connect_bare(ClientOptions::default().require_contract_version(1u32))
            .err()
            .expect("a hello without contract_version cannot satisfy a requirement");
        assert_eq!(err.code, CONTRACT_VERSION_MISMATCH);
        // Without a requirement the gate is off.
        assert!(connect_bare(ClientOptions::default()).is_ok());
    }

    /// A malformed stdout line reaches the sink on the reader thread; the
    /// connection keeps going.
    #[cfg(feature = "supervisor")]
    #[test]
    fn malformed_stdout_lines_reach_the_protocol_sink() {
        let (tx, rx) = std::sync::mpsc::channel();
        let input = b"{\"type\":\"hello\",\"engine\":\"x\",\"version\":\"1\",\"contract_version\":1}\nnot json\n";
        let opts = ClientOptions::default().with_protocol_error_sink(move |e: &ProtocolError| {
            let _ = tx.send(e.clone());
        });
        let _client =
            EngineClient::connect_opts(Cursor::new(input.to_vec()), Vec::<u8>::new(), opts)
                .unwrap();
        let e = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the sink saw the malformed line");
        assert_eq!(e.line, "not json");
    }
}
