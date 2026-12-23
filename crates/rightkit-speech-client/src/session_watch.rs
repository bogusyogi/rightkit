//! A standing subscription to the running speech host's session events: connect, check health,
//! subscribe, read until the host goes, and try again with a growing pause. The host app turns the
//! signals into what it shows.

use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{
    pid_alive, read_live_record, ServiceEnvelope, ServiceRecord, SessionEventFrame,
    SessionSubscription, SERVICE_PROTOCOL_MAJOR, SERVICE_PROTOCOL_MINOR_SESSION,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(250);
const LIVENESS_EVERY: Duration = Duration::from_secs(1);
const BACKOFF_MIN: Duration = Duration::from_millis(500);
const BACKOFF_MAX: Duration = Duration::from_secs(10);

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);

/// How this subscriber names itself to the host.
#[derive(Debug, Clone, Copy)]
pub struct SessionWatch {
    pub trace_id: &'static str,
    pub subscriber: &'static str,
    /// Prefix of request ids and of the two threads' names.
    pub name: &'static str,
}

pub enum SessionSignal<'a> {
    /// Subscribed; earlier state is void.
    Connected,
    Event(&'a SessionEventFrame),
    /// No host answered, or the connection ended.
    NoHost,
    /// The host does not send session events.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    NoHost,
    Protocol(String),
    Unsupported(String),
    Io(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::NoHost => f.write_str("no speech host answered"),
            SessionError::Protocol(m) => write!(f, "speech protocol: {m}"),
            SessionError::Unsupported(m) => write!(f, "speech host unsupported: {m}"),
            SessionError::Io(m) => write!(f, "speech io: {m}"),
        }
    }
}

impl std::error::Error for SessionError {}

enum Incoming {
    Frame(Box<ServiceEnvelope>),
    Closed,
}

struct Link {
    config: SessionWatch,
    writer: Box<dyn Write + Send>,
    rx: Receiver<Incoming>,
    abort: Arc<dyn Fn() + Send + Sync>,
    record: ServiceRecord,
}

impl Drop for Link {
    fn drop(&mut self) {
        (self.abort)();
    }
}

fn request_id(config: &SessionWatch) -> String {
    format!(
        "{}-{}-{}",
        config.name,
        std::process::id(),
        REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

fn open_link(config: SessionWatch, suite_root: &Path) -> Result<Link, SessionError> {
    let record = read_live_record(suite_root).ok_or(SessionError::NoHost)?;
    if record.protocol_major != SERVICE_PROTOCOL_MAJOR {
        return Err(SessionError::Protocol(format!(
            "host speaks major {}",
            record.protocol_major
        )));
    }
    if record.protocol_minor < SERVICE_PROTOCOL_MINOR_SESSION {
        return Err(SessionError::Unsupported(format!(
            "host protocol minor {} is below {}",
            record.protocol_minor, SERVICE_PROTOCOL_MINOR_SESSION
        )));
    }
    let stream = rightkit_daemon::open_stream(&record.endpoint)
        .map_err(|e| SessionError::Io(e.to_string()))?;
    let abort = stream.abort_handle();
    let (tx, rx) = mpsc::channel();
    let mut reader = BufReader::new(stream.reader);
    std::thread::Builder::new()
        .name(format!("{}-voice-read", config.name))
        .spawn(move || {
            let mut buf = Vec::new();
            loop {
                let message = match rightkit_sidecar::read_json_line::<_, ServiceEnvelope>(
                    &mut reader,
                    &mut buf,
                    FRAME_LIMIT,
                ) {
                    Ok(Some(frame)) => Incoming::Frame(Box::new(frame)),
                    Ok(None) | Err(_) => Incoming::Closed,
                };
                let stop = matches!(message, Incoming::Closed);
                if tx.send(message).is_err() || stop {
                    return;
                }
            }
        })
        .map_err(|e| SessionError::Io(e.to_string()))?;
    Ok(Link {
        config,
        writer: stream.writer,
        rx,
        abort,
        record,
    })
}

impl Link {
    fn send(&mut self, mut frame: ServiceEnvelope) -> Result<(), SessionError> {
        frame.protocol_minor = SERVICE_PROTOCOL_MINOR_SESSION as u16;
        let mut line =
            serde_json::to_string(&frame).map_err(|e| SessionError::Io(e.to_string()))?;
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .and_then(|_| self.writer.flush())
            .map_err(|e| SessionError::Io(e.to_string()))
    }

    fn await_reply(&mut self, request_id: &str) -> Result<ServiceEnvelope, SessionError> {
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SessionError::Io("handshake timed out".into()));
            }
            match self.rx.recv_timeout(left) {
                Ok(Incoming::Frame(f)) if f.error.is_some() => return Ok(*f),
                Ok(Incoming::Frame(f)) if f.request_id == request_id => return Ok(*f),
                Ok(Incoming::Frame(_)) => {}
                Ok(Incoming::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(SessionError::Io("speech host closed the connection".into()));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn handshake(&mut self) -> Result<(), SessionError> {
        let id = request_id(&self.config);
        self.send(ServiceEnvelope::health(&id, self.config.trace_id))?;
        let reply = self.await_reply(&id)?;
        if let Some(e) = &reply.error {
            return Err(SessionError::Protocol(format!("{}: {}", e.code, e.message)));
        }
        match reply.health_status() {
            Some("unavailable") | None => Err(SessionError::Protocol("host unavailable".into())),
            Some(_) => Ok(()),
        }
    }

    fn subscribe(&mut self) -> Result<(), SessionError> {
        let id = request_id(&self.config);
        let subscription = SessionSubscription {
            subscriber: self.config.subscriber.into(),
            renders: true,
        };
        self.send(ServiceEnvelope::session_subscribe(
            &id,
            self.config.trace_id,
            &subscription,
        ))?;
        let reply = self.await_reply(&id)?;
        match reply.error {
            Some(e) => Err(SessionError::Unsupported(format!(
                "{}: {}",
                e.code, e.message
            ))),
            None => Ok(()),
        }
    }

    fn unsubscribe(&mut self, failed: &mut dyn FnMut(&SessionError)) {
        let frame = ServiceEnvelope::session_unsubscribe(
            &request_id(&self.config),
            self.config.trace_id,
            self.config.subscriber,
        );
        if let Err(error) = self.send(frame) {
            failed(&error);
        }
    }
}

/// The running watch. Dropping it stops the thread.
pub struct SessionWatcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SessionWatcher {
    /// Stops and joins; the error is the watch thread's panic.
    pub fn stop(&mut self) -> std::thread::Result<()> {
        self.stop.store(true, Ordering::SeqCst);
        match self.thread.take() {
            Some(thread) => thread.join(),
            None => Ok(()),
        }
    }
}

impl Drop for SessionWatcher {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Watches the host of the suite at `suite_root` on its own thread. `unsubscribe_failed` hears of a
/// goodbye the host did not take.
pub fn watch_sessions(
    config: SessionWatch,
    suite_root: PathBuf,
    mut on: impl FnMut(SessionSignal<'_>) + Send + 'static,
    mut unsubscribe_failed: impl FnMut(&SessionError) + Send + 'static,
) -> std::io::Result<SessionWatcher> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name(format!("{}-voice-watch", config.name))
        .spawn(move || run(config, &suite_root, &flag, &mut on, &mut unsubscribe_failed))?;
    Ok(SessionWatcher {
        stop,
        thread: Some(thread),
    })
}

fn run(
    config: SessionWatch,
    suite_root: &Path,
    stop: &AtomicBool,
    on: &mut dyn FnMut(SessionSignal<'_>),
    unsubscribe_failed: &mut dyn FnMut(&SessionError),
) {
    let mut backoff = BACKOFF_MIN;
    while !stop.load(Ordering::SeqCst) {
        let connected = open_link(config, suite_root).and_then(|mut link| {
            link.handshake()?;
            link.subscribe()?;
            Ok(link)
        });
        match connected {
            Ok(mut link) => {
                backoff = BACKOFF_MIN;
                on(SessionSignal::Connected);
                pump(&mut link, stop, on);
                link.unsubscribe(unsubscribe_failed);
                if !stop.load(Ordering::SeqCst) {
                    on(SessionSignal::NoHost);
                }
            }
            Err(SessionError::Unsupported(_)) => {
                on(SessionSignal::Unsupported);
                backoff = BACKOFF_MAX;
            }
            Err(_) => {
                on(SessionSignal::NoHost);
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
        let until = Instant::now() + backoff;
        while Instant::now() < until && !stop.load(Ordering::SeqCst) {
            rightkit_wait::named("rightkit-speech-client session backoff pause").settle(POLL);
        }
    }
}

fn pump(link: &mut Link, stop: &AtomicBool, on: &mut dyn FnMut(SessionSignal<'_>)) {
    let mut last_check = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match link.rx.recv_timeout(POLL) {
            Ok(Incoming::Frame(envelope)) => {
                if envelope.error.is_some() {
                    continue;
                }
                if let Some(event) = envelope.session_event() {
                    on(SessionSignal::Event(&event));
                }
            }
            Ok(Incoming::Closed) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if last_check.elapsed() >= LIVENESS_EVERY {
                    last_check = Instant::now();
                    if !pid_alive(link.record.pid) {
                        return;
                    }
                }
            }
        }
    }
}
