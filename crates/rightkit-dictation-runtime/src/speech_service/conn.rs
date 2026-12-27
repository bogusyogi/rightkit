//! Per-connection frame handling for the speech service endpoint.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rightkit_dictation_core::engine::{is_duration_limit_message, ERROR_DURATION_LIMIT};
use rightkit_sidecar::{
    encode_json_line, read_line_bytes_observed, write_encoded_line_flush, FrameError, LimitCounts,
    ReadLimits, ReadOptions, ReceivedLine, Terminator,
};
use rightkit_speech_client::{
    is_allowed_schema, ExtendedRequest, FileTranscript, HostRole, QueueReason, ServiceEnvelope,
    ServiceRequest, CAPABILITY_QUEUE, CAPABILITY_SESSION_EVENTS, CAPABILITY_VERBATIM,
    ERROR_HOST_HANDOFF, ERROR_JOB_UNKNOWN, ERROR_NOT_ALLOWED, QUEUE_KEEPALIVE_MS,
    QUEUE_RESULT_RETENTION_MS, SCHEMA_SESSION_CONTROL, SERVICE_ALLOWED_SCHEMAS_SESSION,
    SERVICE_PROTOCOL_MINOR_QUEUE, SERVICE_PROTOCOL_MINOR_SESSION,
};

use super::session_events::{self, Subscriber};
use crate::runtime::EngineRuntime;

const MAX_LINE: u64 = 1 << 20;
/// The most payload bytes an outbound frame may have. This service's own reader (`read_service_line`) counts the line
/// terminator in `MAX_LINE` (a terminated line may be `MAX_LINE` raw bytes, newline included), and the owner encoder's limit
/// counts the payload without it, so the limit for encoding and writing is one less. The peer `rightkit-speech-client`
/// reads with its own, larger frame limit (16 MiB); this cap is the conservative service-side bound.
const MAX_PAYLOAD: usize = MAX_LINE as usize - 1;

pub struct Ctx {
    pub runtime: Arc<Mutex<EngineRuntime>>,
    pub role: HostRole,
    pub accepting: AtomicBool,
    pub connections: AtomicUsize,
    pub last_activity: Mutex<Instant>,
    pub next_conn: AtomicU64,
    jobs: Mutex<Jobs>,
}

impl Ctx {
    pub fn new(runtime: Arc<Mutex<EngineRuntime>>, role: HostRole) -> Self {
        Self {
            runtime,
            role,
            accepting: AtomicBool::new(true),
            connections: AtomicUsize::new(0),
            last_activity: Mutex::new(Instant::now()),
            next_conn: AtomicU64::new(0),
            jobs: Mutex::new(Jobs::default()),
        }
    }

    pub fn touch(&self) {
        *self.last_activity.lock() = Instant::now();
    }
}

// Socket I/O must never run under the global job lock. A stalled subscriber
// loses only its connection; accepted jobs remain available for replay.
struct Outbound {
    // One owner-encoded frame: compact JSON plus its newline.
    tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    closed: Arc<AtomicBool>,
    disconnect: Arc<dyn Fn() + Send + Sync>,
}
type SharedWriter = Arc<Outbound>;

impl Outbound {
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            (self.disconnect)();
        }
    }
}

/// Code of the terminal error a client gets when its reply could not be encoded within `MAX_LINE`.
pub const ERROR_REPLY_TOO_LARGE: &str = "E_REPLY_TOO_LARGE";

fn stamp(frame: &ServiceEnvelope) -> ServiceEnvelope {
    let mut frame = frame.clone();
    frame.protocol_minor = SERVICE_PROTOCOL_MINOR_QUEUE as u16;
    frame.engine_version = super::engine_version();
    frame
}

/// The line to enqueue for `frame`. The owner encoder refuses a frame the peer's reader could not
/// take (a line over `MAX_LINE` raw bytes with its newline, so a payload over `MAX_PAYLOAD`) or one with an embedded newline. A refused frame is never dropped silently: the client is
/// waiting on that request id, so it gets a small terminal error frame for the same id instead. `None` only when even that
/// cannot be encoded, and the caller then closes the connection so the client reconnects instead of hanging.
fn encode_outbound(frame: &ServiceEnvelope) -> Option<Vec<u8>> {
    let frame = stamp(frame);
    match encode_json_line(&frame, MAX_PAYLOAD) {
        Ok(line) => Some(line),
        Err(error) => {
            tracing::warn!(event = "service_frame_encode_failed", %error, request_id = %frame.request_id);
            let replacement = stamp(&error_frame(
                &frame.request_id,
                ERROR_REPLY_TOO_LARGE,
                "the reply is too large to send",
                false,
            ));
            encode_json_line(&replacement, MAX_PAYLOAD).ok()
        }
    }
}

fn send(writer: &SharedWriter, frame: &ServiceEnvelope) {
    let Some(line) = encode_outbound(frame) else {
        writer.close();
        return;
    };
    if writer.closed.load(Ordering::Acquire) {
        return;
    }
    if let Err(error) = writer.tx.try_send(line) {
        tracing::warn!(event = "service_client_backpressure", %error);
        writer.close();
    }
}

static TRACE: AtomicU64 = AtomicU64::new(1);

fn trace_id() -> String {
    format!("svc-{}", TRACE.fetch_add(1, Ordering::Relaxed))
}

/// Engine label echoed on file results; verbatim jobs are tagged so callers can tell the modes apart.
fn result_engine(base: &str, verbatim: bool) -> String {
    if verbatim {
        format!("{base}+verbatim")
    } else {
        base.to_string()
    }
}

/// Privacy-denied reads keep their typed code so clients can name the grant.
fn file_error_code(message: &str) -> &'static str {
    if message.starts_with("E_PERMISSION") {
        "E_PERMISSION"
    } else if message.contains(ERROR_HOST_HANDOFF) {
        ERROR_HOST_HANDOFF
    } else if is_duration_limit_message(message) {
        ERROR_DURATION_LIMIT
    } else {
        "E_ENGINE"
    }
}

pub fn error_frame(
    request_id: &str,
    code: &str,
    message: &str,
    retryable: bool,
) -> ServiceEnvelope {
    ServiceEnvelope::error(request_id, &trace_id(), code, message, retryable)
}

/// Parse + validate one line. `Err` carries the best-effort request id.
fn parse_line(line: &str) -> Result<ServiceEnvelope, (String, String)> {
    let value: serde_json::Value =
        serde_json::from_str(line).map_err(|e| (String::new(), format!("malformed frame: {e}")))?;
    let rid = value
        .get("request_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let frame: ServiceEnvelope =
        serde_json::from_value(value).map_err(|e| (rid.clone(), format!("invalid frame: {e}")))?;
    frame
        .validate_envelope()
        .map_err(|e| (rid, format!("invalid frame: {e}")))?;
    Ok(frame)
}

/// Pure gate: `Some(error code)` when the schema must be rejected.
pub fn reject_code(schema: &str) -> Option<&'static str> {
    (!is_allowed_schema(schema)).then_some(ERROR_NOT_ALLOWED)
}

/// The gate for a connection that may have declared protocol minor 5: the session control schema
/// passes only then. The minor-4 cancel and capture schemas stay rejected, as this host does not
/// implement them. With `session_capable` false this is [`reject_code`].
fn reject_code_for(schema: &str, session_capable: bool) -> Option<&'static str> {
    if session_capable && SERVICE_ALLOWED_SCHEMAS_SESSION.contains(&schema) {
        return None;
    }
    reject_code(schema)
}

/// Most session subscriptions one connection may hold.
const MAX_SUBSCRIPTIONS_PER_CONN: usize = 4;

/// What one connection has negotiated. A client declares protocol minor 5 by setting
/// `protocol_minor` on its request frames (the envelope field); a client that does not, which is
/// every client below minor 5, is served exactly as before. Subscriptions end with the connection.
struct ConnState {
    declared_minor: u32,
    subscriptions: Vec<Arc<Subscriber>>,
}

impl ConnState {
    fn new() -> Self {
        Self {
            declared_minor: 0,
            subscriptions: Vec::new(),
        }
    }

    fn note_minor(&mut self, minor: u16) {
        self.declared_minor = self.declared_minor.max(u32::from(minor));
    }

    fn session_capable(&self) -> bool {
        self.declared_minor >= SERVICE_PROTOCOL_MINOR_SESSION
    }

    fn unsubscribe(&mut self, name: &str) {
        self.subscriptions.retain(|subscriber| {
            let matches = subscriber.name() == name;
            if matches {
                session_events::unregister(subscriber);
            }
            !matches
        });
    }

    fn unsubscribe_all(&mut self) {
        for subscriber in self.subscriptions.drain(..) {
            session_events::unregister(&subscriber);
        }
    }
}

impl Drop for ConnState {
    fn drop(&mut self) {
        self.unsubscribe_all();
    }
}

/// Encode one session event frame. It is the only frame this host stamps with minor 5; every
/// other frame keeps the minor-3 stamp.
fn encode_event(frame: &ServiceEnvelope) -> Option<Vec<u8>> {
    let mut frame = frame.clone();
    frame.protocol_minor = SERVICE_PROTOCOL_MINOR_SESSION as u16;
    frame.engine_version = super::engine_version();
    match encode_json_line(&frame, MAX_PAYLOAD) {
        Ok(line) => Some(line),
        Err(error) => {
            tracing::warn!(event = "session_event_encode_failed", %error);
            None
        }
    }
}

/// Drain one subscription into its connection's outbound queue on a thread of its own, so
/// neither the publisher nor the connection's reader ever waits on the socket. A full outbound
/// queue makes this thread wait; the subscription's own queue then drops its oldest events. It
/// never closes the connection for being slow.
fn spawn_event_pump(subscriber: Arc<Subscriber>, writer: &SharedWriter) -> std::io::Result<()> {
    let writer = Arc::downgrade(writer);
    std::thread::Builder::new()
        .name("hr-speech-events".into())
        .spawn(move || {
            'events: while let Some(event) = subscriber.next() {
                let envelope = ServiceEnvelope::session_event_frame(
                    "session-event",
                    &trace_id(),
                    event.utterance_id.as_deref().unwrap_or(""),
                    &event,
                );
                let Some(mut line) = encode_event(&envelope) else {
                    continue;
                };
                loop {
                    let Some(writer) = writer.upgrade() else {
                        break 'events;
                    };
                    if writer.closed.load(Ordering::Acquire) {
                        break 'events;
                    }
                    match writer.tx.try_send(line) {
                        Ok(()) => break,
                        Err(std::sync::mpsc::TrySendError::Full(back)) => {
                            line = back;
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break 'events,
                    }
                }
            }
            session_events::unregister(&subscriber);
        })
        .map(|_| ())
}

/// One line from a service client, as text. `None` closes the connection: EOF,
/// a line over `MAX_LINE` raw bytes (terminator included, never drained), invalid
/// UTF-8, or a read error, as the old `take(MAX_LINE).read_line` loop did. Blank
/// lines are returned for the caller to skip. `touch` runs once for every line
/// that arrives, blank or not, before the caller acts on it.
fn read_service_line<R: BufRead>(
    reader: &mut R,
    conn_id: u64,
    touch: &mut dyn FnMut(),
) -> Option<String> {
    let opts = ReadOptions {
        skip_empty_lines: false,
        skip_whitespace_only_lines: false,
        limit_counts: LimitCounts::RawLineBytes,
        limits: ReadLimits {
            max_discard: 0,
            ..ReadLimits::default()
        },
        ..ReadOptions::default()
    };
    let mut seen: Option<ReceivedLine> = None;
    let result = read_line_bytes_observed(
        reader,
        &mut Vec::new(),
        MAX_LINE as usize,
        opts,
        &mut |line| seen = Some(line),
    );
    // The old rule: a `\n`-terminated line may be MAX_LINE raw bytes; an unterminated
    // line must be shorter, since `take(MAX_LINE)` ending without `\n` means "too long".
    let within = seen.is_some_and(|line| match line.terminator {
        Terminator::None => (line.raw_len as u64) < MAX_LINE,
        _ => line.raw_len as u64 <= MAX_LINE,
    });
    let bytes = match result {
        Ok(Some(bytes)) if within => bytes,
        Ok(Some(_)) | Err(FrameError::TooLarge { .. }) => {
            tracing::warn!(event = "service_client_frame_too_large", conn_id);
            return None;
        }
        Ok(None) => return None,
        Err(FrameError::EmptyLine) if within => {
            touch();
            return Some(String::new());
        }
        Err(_) => return None,
    };
    let text = String::from_utf8(bytes).ok()?;
    touch();
    Some(text)
}

pub fn serve(
    ctx: Arc<Ctx>,
    reader: Box<dyn Read + Send>,
    mut socket_writer: Box<dyn Write + Send>,
    disconnect: Arc<dyn Fn() + Send + Sync>,
) {
    let conn_id = ctx.next_conn.fetch_add(1, Ordering::Relaxed) + 1;
    ctx.connections.fetch_add(1, Ordering::SeqCst);
    ctx.touch();
    tracing::info!(
        event = "service_client_connected",
        conn_id,
        "service client connected"
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
    let closed = Arc::new(AtomicBool::new(false));
    let writer = Arc::new(Outbound {
        tx,
        closed: closed.clone(),
        disconnect: disconnect.clone(),
    });
    if let Err(error) = std::thread::Builder::new()
        .name("hr-speech-send".into())
        .spawn(move || {
            while let Ok(line) = rx.recv() {
                if closed.load(Ordering::Acquire) {
                    break;
                }
                let result = write_encoded_line_flush(&mut socket_writer, &line, MAX_PAYLOAD);
                if let Err(error) = result {
                    tracing::warn!(event = "service_client_write_failed", conn_id, %error);
                    if !closed.swap(true, Ordering::AcqRel) {
                        disconnect();
                    }
                    break;
                }
            }
        })
    {
        tracing::error!(event = "service_client_writer_failed", conn_id, %error);
        writer.close();
    }
    let mut reader = std::io::BufReader::new(reader);
    let mut conn = ConnState::new();
    while let Some(text) = read_service_line(&mut reader, conn_id, &mut || ctx.touch()) {
        let line = text.trim();
        if line.is_empty() {
            continue;
        }
        let frame = match parse_line(line) {
            Ok(frame) => frame,
            Err((rid, message)) => {
                tracing::warn!(event = "service_client_bad_frame", conn_id, %message);
                send(&writer, &error_frame(&rid, "E_BAD_FRAME", &message, false));
                continue;
            }
        };
        let rid = frame.request_id.clone();
        conn.note_minor(frame.protocol_minor);
        if let Some(code) = reject_code_for(&frame.schema_name, conn.session_capable()) {
            send(
                &writer,
                &error_frame(
                    &rid,
                    code,
                    "request not allowed on the speech service",
                    false,
                ),
            );
            continue;
        }
        handle_frame(&ctx, frame, &writer, &cancel, &mut conn);
    }
    cancel.store(true, Ordering::SeqCst);
    conn.unsubscribe_all();
    // Accepted jobs belong to request IDs, not sockets; reconnect can attach.
    writer.close();
    ctx.jobs.lock().entries.values_mut().for_each(|job| {
        job.listeners.retain(|w| {
            w.upgrade()
                .is_some_and(|w| !w.closed.load(Ordering::Acquire))
        })
    });
    ctx.connections.fetch_sub(1, Ordering::SeqCst);
    ctx.touch();
    tracing::info!(
        event = "service_client_closed",
        conn_id,
        "service client closed"
    );
}

fn handle_frame(
    ctx: &Arc<Ctx>,
    frame: ServiceEnvelope,
    writer: &SharedWriter,
    _cancel: &Arc<AtomicBool>,
    conn: &mut ConnState,
) {
    let rid = frame.request_id.clone();
    let tid = trace_id();
    if frame.schema_name == SCHEMA_SESSION_CONTROL {
        // Only a connection that declared minor 5 gets here (`reject_code_for`).
        handle_session_control(&frame, writer, conn);
        return;
    }
    match frame.request() {
        Ok(ServiceRequest::Health) => send(writer, &ServiceEnvelope::health(&rid, &tid)),
        Ok(ServiceRequest::Capabilities) => {
            let listed: &[&str] = if conn.session_capable() {
                &[
                    CAPABILITY_VERBATIM,
                    CAPABILITY_QUEUE,
                    CAPABILITY_SESSION_EVENTS,
                ]
            } else {
                &[CAPABILITY_VERBATIM, CAPABILITY_QUEUE]
            };
            send(
                writer,
                &ServiceEnvelope::capabilities_with(&rid, &tid, &[], listed),
            );
        }
        Ok(ServiceRequest::Info) => {
            let info = ctx.runtime.lock().engine_info();
            send(
                writer,
                &ServiceEnvelope::info(&rid, &tid, info.cold_load_s, Some(super::engine_version())),
            );
        }
        Ok(ServiceRequest::FileTranscription { path }) => {
            if !ctx.accepting.load(Ordering::SeqCst) {
                send(
                    writer,
                    &error_frame(
                        &rid,
                        ERROR_HOST_HANDOFF,
                        "speech service host is handing off",
                        true,
                    ),
                );
                return;
            }
            if rid.is_empty() {
                send(
                    writer,
                    &error_frame(&rid, "E_BAD_FRAME", "request_id must not be empty", false),
                );
                return;
            }
            enqueue(ctx, &rid, PathBuf::from(path), frame.file_options(), writer);
        }
        Ok(ServiceRequest::Status { job_id }) => {
            let mut jobs = ctx.jobs.lock();
            jobs.prune();
            if let Some(job) = jobs.entries.get(&job_id) {
                let mut reply = job.frame.clone();
                reply.request_id = rid;
                send(writer, &reply);
            } else {
                send(
                    writer,
                    &error_frame(
                        &rid,
                        ERROR_JOB_UNKNOWN,
                        "file job is unknown or expired",
                        false,
                    ),
                );
            }
        }
        Err(message) => send(writer, &error_frame(&rid, "E_BAD_FRAME", message, false)),
    }
}

/// `session_subscribe` / `session_unsubscribe` from a connection that declared minor 5 and that
/// peer trust already admitted (`transport::listen` closes any other peer before a byte is read).
/// A subscribe is answered with an `engine_health` ok frame for the request id; an unsubscribe is
/// fire and forget.
fn handle_session_control(frame: &ServiceEnvelope, writer: &SharedWriter, conn: &mut ConnState) {
    let rid = frame.request_id.clone();
    match frame.request_extended() {
        Ok(ExtendedRequest::SessionSubscribe(subscription)) => {
            conn.unsubscribe(&subscription.subscriber);
            if conn.subscriptions.len() >= MAX_SUBSCRIPTIONS_PER_CONN {
                send(
                    writer,
                    &error_frame(
                        &rid,
                        "E_SUBSCRIBE_LIMIT",
                        "too many session subscriptions on this connection",
                        false,
                    ),
                );
                return;
            }
            let subscriber = session_events::register(&subscription);
            if let Err(error) = spawn_event_pump(subscriber.clone(), writer) {
                session_events::unregister(&subscriber);
                tracing::error!(event = "session_event_pump_failed", %error);
                send(
                    writer,
                    &error_frame(&rid, "E_ENGINE", "session events are unavailable", true),
                );
                return;
            }
            conn.subscriptions.push(subscriber);
            send(writer, &ServiceEnvelope::health(&rid, &trace_id()));
        }
        Ok(ExtendedRequest::SessionUnsubscribe { subscriber }) => conn.unsubscribe(&subscriber),
        Ok(_) => send(
            writer,
            &error_frame(
                &rid,
                ERROR_NOT_ALLOWED,
                "request not allowed on the speech service",
                false,
            ),
        ),
        Err(message) => send(writer, &error_frame(&rid, "E_BAD_FRAME", message, false)),
    }
}

#[derive(Default)]
struct Jobs {
    entries: HashMap<String, Job>,
    queue: VecDeque<String>,
    dispatching: bool,
}

struct Job {
    path: PathBuf,
    mode: FileMode,
    progress: Arc<crate::worker::FileProgress>,
    frame: ServiceEnvelope,
    listeners: Vec<Weak<Outbound>>,
    finished: Option<Instant>,
    last_sent: Instant,
}

impl Jobs {
    fn prune(&mut self) {
        self.entries.retain(|_, job| {
            job.finished
                .is_none_or(|t| t.elapsed() < Duration::from_millis(QUEUE_RESULT_RETENTION_MS))
        });
    }
}

fn broadcast(job: &mut Job) {
    job.listeners.retain(|listener| {
        if let Some(writer) = listener.upgrade() {
            send(&writer, &job.frame);
            !writer.closed.load(Ordering::Acquire)
        } else {
            false
        }
    });
    job.last_sent = Instant::now();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileMode {
    Default,
    Verbatim,
    English,
}

impl FileMode {
    fn from_options(options: &rightkit_speech_client::FileOptions) -> Self {
        if options.verbatim {
            Self::Verbatim
        } else if options
            .language
            .as_deref()
            .is_some_and(|lang| lang.eq_ignore_ascii_case("en"))
        {
            Self::English
        } else {
            Self::Default
        }
    }

    fn finish(self, mut file: FileTranscript) -> FileTranscript {
        if self == Self::English {
            rightkit_dictation_inference::subtitle_export::english_file_n0(&mut file);
            file.text = crate::text_polish::polish(&file.text);
        }
        file
    }
}

fn enqueue(
    ctx: &Arc<Ctx>,
    id: &str,
    path: PathBuf,
    options: rightkit_speech_client::FileOptions,
    writer: &SharedWriter,
) {
    let mode = FileMode::from_options(&options);
    let verbatim = options.verbatim;
    let mut jobs = ctx.jobs.lock();
    jobs.prune();
    if let Some(job) = jobs.entries.get_mut(id) {
        send(writer, &job.frame);
        if job.finished.is_none()
            && !job
                .listeners
                .iter()
                .any(|w| Weak::ptr_eq(w, &Arc::downgrade(writer)))
        {
            job.listeners.push(Arc::downgrade(writer));
        }
        return;
    }
    // Retain every admitted terminal result for ten minutes; bound admission.
    if jobs.entries.len() >= 512 {
        send(
            writer,
            &error_frame(
                id,
                "E_QUEUE_FULL",
                "speech service job capacity reached",
                true,
            ),
        );
        return;
    }
    let position = jobs.queue.len() as u32;
    let reason = if !ctx.runtime.lock().is_idle() {
        QueueReason::DictationActive
    } else if position > 0 {
        QueueReason::BehindJobs
    } else {
        QueueReason::LoadingModel
    };
    let frame = ServiceEnvelope::job_progress(
        id,
        &trace_id(),
        "queued",
        Some(position),
        Some(&reason),
        None,
    );
    send(writer, &frame);
    jobs.entries.insert(
        id.into(),
        Job {
            path,
            mode,
            progress: Arc::new(crate::worker::FileProgress::default()),
            frame,
            listeners: vec![Arc::downgrade(writer)],
            finished: None,
            last_sent: Instant::now(),
        },
    );
    jobs.queue.push_back(id.into());
    tracing::info!(
        event = "service_file_queued",
        job_id = id,
        position,
        verbatim,
        reason = reason.as_str()
    );
    if jobs.dispatching {
        return;
    }
    jobs.dispatching = true;
    drop(jobs);
    let thread_ctx = ctx.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("hr-speech-queue".into())
        .spawn(move || dispatch(thread_ctx))
    {
        let mut jobs = ctx.jobs.lock();
        jobs.dispatching = false;
        let ids: Vec<_> = jobs.queue.drain(..).collect();
        for id in ids {
            if let Some(job) = jobs.entries.get_mut(&id) {
                job.frame = error_frame(&id, "E_ENGINE", &error.to_string(), true);
                job.finished = Some(Instant::now());
                broadcast(job);
            }
        }
        tracing::error!(event = "service_file_dispatch_failed", %error);
    }
}

fn refresh(ctx: &Ctx) {
    let dictation = !ctx.runtime.lock().is_idle();
    let mut jobs = ctx.jobs.lock();
    let ids: Vec<_> = jobs.queue.iter().cloned().collect();
    for (position, id) in ids.iter().enumerate() {
        let job = jobs.entries.get_mut(id).expect("queued job exists");
        let paused = dictation || job.progress.paused.load(Ordering::Acquire);
        let lease_wait = position == 0 && !paused && super::lease::lease_wait_active();
        let running =
            position == 0 && job.progress.started.load(Ordering::Acquire) && !paused && !lease_wait;
        let reason = if paused {
            QueueReason::DictationActive
        } else if position > 0 {
            QueueReason::BehindJobs
        } else if lease_wait {
            QueueReason::Other(QueueReason::WAITING_FOR_MODEL_LEASE.into())
        } else {
            QueueReason::LoadingModel
        };
        let fraction = (job.progress.done.load(Ordering::Acquire) as f32
            / job.progress.total.load(Ordering::Acquire).max(1) as f32)
            .clamp(0.0, 1.0);
        let frame = ServiceEnvelope::job_progress(
            id,
            &job.frame.trace_id,
            if running { "running" } else { "queued" },
            (!running).then_some(position as u32),
            (!running).then_some(&reason),
            running.then_some(fraction),
        );
        let changed = job.frame.payload != frame.payload;
        if changed || job.last_sent.elapsed() >= Duration::from_millis(QUEUE_KEEPALIVE_MS / 2) {
            job.frame = frame;
            broadcast(job);
            if changed {
                tracing::info!(event = "service_file_state", job_id = %id, running, fraction, reason = reason.as_str());
            }
        }
    }
}

fn dispatch(ctx: Arc<Ctx>) {
    loop {
        let (id, path, mode, progress) = {
            let mut jobs = ctx.jobs.lock();
            jobs.prune();
            let Some(id) = jobs.queue.front().cloned() else {
                jobs.dispatching = false;
                return;
            };
            let job = &jobs.entries[&id];
            (id, job.path.clone(), job.mode, job.progress.clone())
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let runtime = ctx.runtime.clone();
        let spawned = std::thread::Builder::new()
            .name("hr-speech-file".into())
            .spawn(move || {
                let handle = runtime.lock().worker_handle();
                let result = handle.and_then(|handle| {
                    handle
                        .transcribe_file_options(
                            path,
                            Arc::new(AtomicBool::new(false)),
                            progress,
                            // English uses raw output so N0 runs before the single polish pass.
                            mode != FileMode::Default,
                        )
                        .map(|file| mode.finish(file))
                });
                let _ = tx.send(result);
            });
        let result = match spawned {
            Err(error) => Err(error.to_string()),
            Ok(_) => loop {
                refresh(&ctx);
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(result) => break result,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break Err("speech file worker disconnected".into()),
                }
            },
        };
        let verbatim = mode == FileMode::Verbatim;
        let lease_error = result
            .as_ref()
            .err()
            .filter(|message| message.starts_with("model_lease_unavailable"))
            .cloned();
        let frame = match result {
            Ok(t) => ServiceEnvelope::file_result_with(
                &id,
                &trace_id(),
                FileTranscript {
                    text: t.text,
                    srt: t.srt,
                    vtt: t.vtt,
                    words: t.words,
                },
                Some(&result_engine(&super::engine_version(), verbatim)),
                None,
            ),
            Err(message) if message.starts_with("model_lease_unavailable") => {
                error_frame(&id, "model_lease_unavailable", &message, true)
            }
            Err(message) => error_frame(
                &id,
                file_error_code(&message),
                &message,
                message.contains(ERROR_HOST_HANDOFF),
            ),
        };
        let failed = frame.error.is_some();
        let mut jobs = ctx.jobs.lock();
        let job = jobs.entries.get_mut(&id).expect("active job exists");
        job.frame = frame;
        job.finished = Some(Instant::now());
        broadcast(job);
        jobs.queue.pop_front();
        if let Some(message) = lease_error {
            let ids: Vec<_> = jobs.queue.drain(..).collect();
            for id in ids {
                let job = jobs.entries.get_mut(&id).expect("queued job exists");
                job.frame = error_frame(&id, "model_lease_unavailable", &message, true);
                job.finished = Some(Instant::now());
                broadcast(job);
                tracing::info!(event = "service_file_completed", job_id = %id, failed = true, verbatim = (job.mode == FileMode::Verbatim));
            }
        }
        drop(jobs);
        ctx.touch();
        tracing::info!(event = "service_file_completed", job_id = %id, failed, verbatim);
    }
}

#[cfg(test)]
mod framing_tests {
    use super::{read_service_line, MAX_LINE};
    use std::io::{BufRead, BufReader, Cursor, Read};

    /// The old accept rule: `take(MAX_LINE).read_line` returns a line that ends in
    /// `\n`, or a shorter unterminated final line. Anything else closes the connection.
    fn legacy_accepts(input: &[u8]) -> bool {
        let mut reader = BufReader::new(Cursor::new(input));
        let mut buf = String::new();
        let n = match Read::by_ref(&mut reader).take(MAX_LINE).read_line(&mut buf) {
            Ok(n) => n,
            Err(_) => return false,
        };
        n != 0 && (buf.ends_with('\n') || (n as u64) < MAX_LINE)
    }

    #[test]
    fn raw_line_boundary_matches_legacy_take_read_line() {
        let max = MAX_LINE as usize;
        // (raw length, terminator): LF, CRLF, or none (unterminated, then EOF).
        let cells: [(usize, &[u8]); 10] = [
            (max - 2, &b"\n"[..]),
            (max - 2, &b"\r\n"[..]),
            (max - 1, &b"\n"[..]),
            (max - 1, &b"\r\n"[..]),
            (max, &b"\n"[..]),
            (max, &b"\r\n"[..]),
            (max + 1, &b"\n"[..]),
            (max + 1, &b"\r\n"[..]),
            (max - 1, &b""[..]),
            (max, &b""[..]),
        ];
        for (raw_len, term) in cells {
            let mut input = vec![b'a'; raw_len - term.len()];
            input.extend_from_slice(term);
            let legacy = legacy_accepts(&input);
            let mut touches = 0;
            let got = read_service_line(&mut BufReader::new(Cursor::new(input)), 1, &mut || {
                touches += 1
            })
            .is_some();
            let expected = if term.is_empty() {
                raw_len < max
            } else {
                raw_len <= max
            };
            assert_eq!(legacy, expected, "legacy, raw {raw_len}, term {term:?}");
            assert_eq!(got, legacy, "crate, raw {raw_len}, term {term:?}");
            assert_eq!(
                touches,
                usize::from(got),
                "touch, raw {raw_len}, term {term:?}"
            );
        }
    }

    #[test]
    fn blank_lines_touch_and_are_returned_for_skipping() {
        let input = b"\n  \t\r\n\r\n{}\n";
        let mut touches = 0;
        let mut reader = BufReader::new(Cursor::new(&input[..]));
        let mut lines = Vec::new();
        while let Some(text) = read_service_line(&mut reader, 1, &mut || touches += 1) {
            lines.push(text);
        }
        assert_eq!(touches, 4);
        assert_eq!(lines.len(), 4);
        let frames: Vec<&str> = lines
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(frames, vec!["{}"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_frame_is_owner_encoded_single_line() {
        let frame = error_frame("r1", ERROR_NOT_ALLOWED, "no", false);
        let bytes = encode_json_line(&frame, MAX_PAYLOAD).expect("encode");
        assert!(bytes.ends_with(b"\n"));
        assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
        let decoded: ServiceEnvelope =
            serde_json::from_slice(&bytes[..bytes.len() - 1]).expect("decode");
        assert_eq!(decoded.request_id, "r1");
    }

    #[test]
    fn oversize_frame_is_refused_before_write() {
        let frame = error_frame("r2", ERROR_NOT_ALLOWED, &"x".repeat(2048), false);
        assert!(encode_json_line(&frame, 256).is_err());
        // The writer refuses an oversize pre-encoded line and writes nothing.
        let mut sink: Vec<u8> = Vec::new();
        let mut line = vec![b'a'; 512];
        line.push(b'\n');
        assert!(write_encoded_line_flush(&mut sink, &line, 256).is_err());
        assert!(sink.is_empty());
    }

    fn writer_with_queue(
        capacity: usize,
    ) -> (
        SharedWriter,
        std::sync::mpsc::Receiver<Vec<u8>>,
        Arc<AtomicBool>,
    ) {
        // `send` stamps the engine version, which reads the persisted backend setting.
        crate::test_support::data_root();
        let (tx, rx) = std::sync::mpsc::sync_channel(capacity);
        let disconnected = Arc::new(AtomicBool::new(false));
        let flag = disconnected.clone();
        let writer = Arc::new(Outbound {
            tx,
            closed: Arc::new(AtomicBool::new(false)),
            disconnect: Arc::new(move || flag.store(true, Ordering::SeqCst)),
        });
        (writer, rx, disconnected)
    }

    #[test]
    fn an_oversize_reply_becomes_a_terminal_error_frame_for_the_same_request() {
        let huge = error_frame(
            "req-77",
            "E_ENGINE",
            &"x".repeat(MAX_LINE as usize + 16),
            false,
        );
        assert!(
            encode_json_line(&huge, MAX_PAYLOAD).is_err(),
            "the reply really is over the limit"
        );
        let (writer, rx, disconnected) = writer_with_queue(4);
        send(&writer, &huge);
        let line = rx
            .try_recv()
            .expect("the client is sent something, never nothing");
        assert!(line.len() < 4096 && line.ends_with(b"\n"));
        let decoded: ServiceEnvelope =
            serde_json::from_slice(&line[..line.len() - 1]).expect("decode");
        assert_eq!(
            decoded.request_id, "req-77",
            "the client waiting on this id is the one told"
        );
        let error = decoded.error.expect("an error frame");
        assert_eq!(error.code, ERROR_REPLY_TOO_LARGE);
        assert!(!error.retryable, "a replay would be just as large");
        assert!(
            !disconnected.load(Ordering::SeqCst),
            "the connection stays up for other requests"
        );
    }

    /// A frame whose encoded line (payload plus newline) is exactly `MAX_LINE` bytes, built from the stamped frame `send` encodes.
    fn frame_with_line_len(len: usize) -> ServiceEnvelope {
        crate::test_support::data_root();
        let base = encode_json_line(
            &stamp(&error_frame("rb", "E_ENGINE", "", false)),
            usize::MAX,
        )
        .expect("encode")
        .len();
        error_frame("rb", "E_ENGINE", &"x".repeat(len - base), false)
    }

    #[test]
    fn the_payload_limit_counts_the_terminator_like_the_peer_reader() {
        use std::io::{BufReader, Cursor};
        // Exactly MAX_LINE raw bytes with the newline: the peer's reader takes it, and it is sent unchanged.
        let at_limit = frame_with_line_len(MAX_LINE as usize);
        let (writer, rx, disconnected) = writer_with_queue(4);
        send(&writer, &at_limit);
        let line = rx.try_recv().expect("sent");
        assert_eq!(
            line.len(),
            MAX_LINE as usize,
            "payload MAX_LINE - 1 plus the newline"
        );
        assert!(!disconnected.load(Ordering::SeqCst));
        let mut touched = 0;
        let read = read_service_line(&mut BufReader::new(Cursor::new(line)), 1, &mut || {
            touched += 1
        });
        assert!(
            read.is_some(),
            "the reader accepts the line the writer sent at the limit"
        );
        // One byte more is over what the reader takes: it becomes the small terminal error frame, not an oversize line.
        let over = frame_with_line_len(MAX_LINE as usize + 1);
        let (writer, rx, _) = writer_with_queue(4);
        send(&writer, &over);
        let line = rx.try_recv().expect("the client is told");
        assert!(line.len() < 4096, "replaced by the small error frame");
        let decoded: ServiceEnvelope =
            serde_json::from_slice(&line[..line.len() - 1]).expect("decode");
        assert_eq!(decoded.error.expect("error").code, ERROR_REPLY_TOO_LARGE);
        // The writer's own limit agrees: an exactly MAX_PAYLOAD payload passes, one more is refused.
        let mut sink: Vec<u8> = Vec::new();
        let mut ok_line = vec![b'a'; MAX_PAYLOAD];
        ok_line.push(b'\n');
        assert!(write_encoded_line_flush(&mut sink, &ok_line, MAX_PAYLOAD).is_ok());
        let mut too_long = vec![b'a'; MAX_PAYLOAD + 1];
        too_long.push(b'\n');
        assert!(write_encoded_line_flush(&mut Vec::new(), &too_long, MAX_PAYLOAD).is_err());
    }

    #[test]
    fn a_reply_within_the_limit_is_sent_unchanged() {
        let (writer, rx, _) = writer_with_queue(4);
        send(&writer, &error_frame("r5", ERROR_NOT_ALLOWED, "no", false));
        let line = rx.try_recv().expect("sent");
        let decoded: ServiceEnvelope =
            serde_json::from_slice(&line[..line.len() - 1]).expect("decode");
        assert_eq!(decoded.error.expect("error").code, ERROR_NOT_ALLOWED);
        assert!(rx.try_recv().is_err(), "exactly one frame");
    }

    #[test]
    fn dictation_schemas_are_rejected_file_requests_are_not() {
        assert_eq!(reject_code("recording_started"), Some(ERROR_NOT_ALLOWED));
        assert_eq!(
            reject_code("replace_engine_config"),
            Some(ERROR_NOT_ALLOWED)
        );
        assert_eq!(reject_code("file_transcription_request"), None);
        assert_eq!(reject_code("engine_health"), None);
    }

    #[test]
    fn error_frame_carries_code_and_request_id() {
        let f = error_frame("r9", ERROR_NOT_ALLOWED, "no", false);
        assert_eq!(f.request_id, "r9");
        assert_eq!(f.error.unwrap().code, ERROR_NOT_ALLOWED);
    }

    #[test]
    fn permission_denied_reads_keep_typed_code() {
        assert_eq!(
            file_error_code("E_PERMISSION: NoteWell is not allowed to read /Volumes/D/a.mp4."),
            "E_PERMISSION"
        );
        assert_eq!(
            file_error_code("ffmpeg could not read this file: Invalid data"),
            "E_ENGINE"
        );
    }

    #[test]
    fn file_language_preserves_other_languages_and_verbatim() {
        use rightkit_speech_client::{FileOptions, TimedWord};
        for (lang, verbatim, expected) in [
            (None, false, FileMode::Default),
            (Some("de"), false, FileMode::Default),
            (Some("pt"), false, FileMode::Default),
            (Some("en"), true, FileMode::Verbatim),
            (Some("en"), false, FileMode::English),
        ] {
            let opts = FileOptions {
                language: lang.map(str::to_owned),
                verbatim,
                ..Default::default()
            };
            let request = ServiceEnvelope::file_request_with("r", "t", "/a.wav".into(), &opts);
            let mode = FileMode::from_options(&request.file_options());
            assert_eq!(mode, expected);
            let before = FileTranscript {
                text: "Um, Umbrella.".into(),
                words: vec![
                    TimedWord::new("Um,", 0, 200),
                    TimedWord::new("Umbrella.", 500, 900),
                ],
                srt: "Um, Umbrella.".into(),
                vtt: "Um, Umbrella.".into(),
            };
            let after = mode.finish(before.clone());
            if expected == FileMode::English {
                assert_eq!(after.text, "Umbrella.");
                assert_eq!(after.words, before.words[1..]);
                for cues in [after.srt, after.vtt] {
                    assert!(cues.contains("Umbrella.") && !cues.contains("Um,"));
                }
            } else {
                assert_eq!(after, before);
            }
        }
    }

    #[test]
    fn result_engine_tags_only_verbatim_jobs() {
        assert_eq!(
            result_engine("rightkit-engine/0.1.0/parakeet-tdt-v3", false),
            "rightkit-engine/0.1.0/parakeet-tdt-v3"
        );
        assert_eq!(
            result_engine("rightkit-engine/0.1.0/parakeet-tdt-v3", true),
            "rightkit-engine/0.1.0/parakeet-tdt-v3+verbatim"
        );
    }

    #[test]
    fn file_result_carries_engine_in_payload() {
        let transcript = FileTranscript {
            text: String::new(),
            srt: String::new(),
            vtt: String::new(),
            words: Vec::new(),
        };
        let env = ServiceEnvelope::file_result_with(
            "r1",
            "t1",
            transcript,
            Some(&result_engine(
                "rightkit-engine/0.1.0/parakeet-tdt-v3",
                true,
            )),
            None,
        );
        let payload = env.payload.expect("file result has payload");
        assert_eq!(
            payload["engine"],
            "rightkit-engine/0.1.0/parakeet-tdt-v3+verbatim"
        );
    }

    #[test]
    fn parse_line_reports_request_id_on_invalid_frame() {
        let (rid, _) = parse_line(r#"{"request_id":"abc"}"#).unwrap_err();
        assert_eq!(rid, "abc");
        assert!(parse_line("not json").is_err());
    }
}
