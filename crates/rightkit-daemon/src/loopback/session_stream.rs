//! The app side of a daemon's per-session event stream (`GET /sessions/{id}/events?after=N`,
//! server-sent events): one reconnecting subscription per session and runtime, each on a thread of
//! its own, with cursors the caller can save and resume from.

use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use futures_util::StreamExt;
use rightkit_http::{AsyncClient, CancelToken, HttpError, Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::app_client::daemon_http_client;
use super::{
    Admission, Classified, CursorHandle, EpochCursor, ReconnectBackoff, ReplayWire, ResumeVia,
    ResyncMarker, SeqFrom,
};

const INITIAL_RECONNECT_DELAY: Duration = Duration::from_secs(1);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);
const MAX_BUFFERED_EVENTS_PER_RUNTIME: usize = 4096;
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const FAILED_AFTER_ATTEMPTS: u32 = 5;
const STATUS_KIND: &str = "streamStatus";

/// Where one session and runtime resumes from.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReplayCursor {
    pub session_id: String,
    #[serde(default)]
    pub runtime_id: String,
    #[serde(default)]
    pub epoch: String,
    pub sequence: u64,
}

/// One event of a session, with the cursor position it was read at.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SequencedEvent {
    pub session_id: String,
    #[serde(default)]
    pub runtime_id: String,
    #[serde(default)]
    pub epoch: String,
    pub sequence: u64,
    pub event: Value,
}

/// The names a host puts on its requests and threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamOptions {
    /// `User-Agent` of the stream requests.
    pub user_agent: String,
    /// A subscription thread is named `<thread_prefix>-<session id>`.
    pub thread_prefix: String,
}

/// Why a transport could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    InvalidAddress(String),
    ClientBuild(String),
}

impl Display for TransportError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidAddress(message) => write!(formatter, "invalid daemon address: {message}"),
            Self::ClientBuild(message) => {
                write!(formatter, "could not create daemon client: {message}")
            }
        }
    }
}

impl Error for TransportError {}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct SubscriptionKey {
    session_id: String,
    runtime_id: String,
}

struct SubscriptionState {
    sender: mpsc::Sender<SequencedEvent>,
    cancelled: Arc<AtomicBool>,
}

struct ClientInner {
    base_url: String,
    token: String,
    http: AsyncClient,
    subscriptions: Mutex<HashMap<SubscriptionKey, SubscriptionState>>,
    pending_events: Mutex<HashMap<SubscriptionKey, VecDeque<SequencedEvent>>>,
    cursors: Mutex<HashMap<SubscriptionKey, CursorHandle>>,
    wire: ReplayWire,
    disconnected: AtomicBool,
    thread_prefix: String,
}

/// The subscriptions to one daemon. Clones share them.
#[derive(Clone)]
pub struct StreamTransport {
    inner: Arc<ClientInner>,
}

impl StreamTransport {
    /// A transport to the daemon at `address` (`http://` is assumed without a scheme) that
    /// resumes each listed session from its cursor. No request is made until a subscription.
    ///
    /// # Errors
    ///
    /// See [`TransportError`].
    pub fn connect(
        options: &StreamOptions,
        address: &str,
        token: impl Into<String>,
        resume_from: Vec<ReplayCursor>,
    ) -> Result<Self, TransportError> {
        let base_url = normalize_address(address)?;
        let http = daemon_http_client(&options.user_agent, &base_url, Duration::from_secs(5), None)
            .map_err(|error| TransportError::ClientBuild(error.to_string()))?;
        let cursors = resume_from
            .into_iter()
            .map(|cursor| {
                (
                    SubscriptionKey {
                        session_id: cursor.session_id,
                        runtime_id: cursor.runtime_id,
                    },
                    CursorHandle::new(EpochCursor::new(
                        Some(cursor.sequence),
                        (!cursor.epoch.is_empty()).then_some(cursor.epoch),
                    )),
                )
            })
            .collect();
        let wire = ReplayWire::default()
            .resume(ResumeVia::AfterQuery("after".into()))
            .seq(SeqFrom::JsonFields(vec!["seq".into(), "sequence".into()]))
            .epoch_field("epoch")
            .resync(ResyncMarker::JsonKind {
                field: "$kind".into(),
                value: "streamResyncRequired".into(),
            })
            .end_pass_on_resync(true);
        Ok(Self {
            inner: Arc::new(ClientInner {
                base_url,
                token: token.into(),
                http,
                subscriptions: Mutex::new(HashMap::new()),
                pending_events: Mutex::new(HashMap::new()),
                cursors: Mutex::new(cursors),
                wire,
                disconnected: AtomicBool::new(false),
                thread_prefix: options.thread_prefix.clone(),
            }),
        })
    }

    /// Stream a session's events. A second subscription to the same pair cancels the first.
    pub fn subscribe(
        &self,
        session_id: impl Into<String>,
        runtime_id: impl Into<String>,
    ) -> mpsc::Receiver<SequencedEvent> {
        let key = SubscriptionKey {
            session_id: session_id.into(),
            runtime_id: runtime_id.into(),
        };
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut subscriptions = lock_recover(&self.inner.subscriptions);
            if let Some(previous) = subscriptions.insert(
                key.clone(),
                SubscriptionState {
                    sender: sender.clone(),
                    cancelled: cancelled.clone(),
                },
            ) {
                previous.cancelled.store(true, Ordering::Release);
            }
            if let Some(buffered) = lock_recover(&self.inner.pending_events).remove(&key) {
                for event in buffered {
                    if let Err(error) = sender.send(event) {
                        eprintln!("[stream] send failed and was ignored: {error:?}");
                    }
                }
            }
        }

        let inner = Arc::clone(&self.inner);
        let thread_name = format!("{}-{}", inner.thread_prefix, key.session_id);
        if let Err(error) = thread::Builder::new().name(thread_name).spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => return,
            };
            runtime.block_on(run_subscription(inner, key, cancelled));
        }) {
            eprintln!("[stream] spawn failed and was ignored: {error:?}");
        }
        receiver
    }

    /// Stop one subscription.
    pub fn unsubscribe(&self, session_id: &str, runtime_id: &str) {
        let key = SubscriptionKey {
            session_id: session_id.to_owned(),
            runtime_id: runtime_id.to_owned(),
        };
        if let Some(subscription) = lock_recover(&self.inner.subscriptions).remove(&key) {
            subscription.cancelled.store(true, Ordering::Release);
        }
    }

    /// The cursor of every session seen or resumed.
    pub fn last_sequences(&self) -> Vec<ReplayCursor> {
        lock_recover(&self.inner.cursors)
            .iter()
            .map(|(key, handle)| {
                let c = handle.snapshot();
                ReplayCursor {
                    session_id: key.session_id.clone(),
                    runtime_id: key.runtime_id.clone(),
                    epoch: c.epoch().unwrap_or_default().to_owned(),
                    sequence: c.last().unwrap_or(0),
                }
            })
            .collect()
    }

    /// Raise a cursor for events the caller read another way; never lowers it.
    pub fn advance_cursor(&self, session_id: &str, runtime_id: &str, sequence: u64) {
        let key = SubscriptionKey {
            session_id: session_id.to_owned(),
            runtime_id: runtime_id.to_owned(),
        };
        cursor_handle(&self.inner, &key).advance(sequence);
    }

    /// Cancel every subscription.
    pub fn shutdown(&self) {
        self.inner.disconnected.store(true, Ordering::Release);
        let subscriptions = std::mem::take(&mut *lock_recover(&self.inner.subscriptions));
        for (_, subscription) in subscriptions {
            subscription.cancelled.store(true, Ordering::Release);
        }
    }
}

async fn run_subscription(
    inner: Arc<ClientInner>,
    key: SubscriptionKey,
    cancelled: Arc<AtomicBool>,
) {
    let mut backoff = ReconnectBackoff::new(INITIAL_RECONNECT_DELAY, MAX_RECONNECT_DELAY);
    let mut consecutive_failures: u32 = 0;
    let mut attempt: u32 = 0;
    while !cancelled.load(Ordering::Acquire) && !inner.disconnected.load(Ordering::Acquire) {
        let after = cursor_handle(&inner, &key).last().unwrap_or(0);
        attempt = attempt.saturating_add(1);
        let outcome = read_stream_once(&inner, &key, after, &cancelled, attempt).await;
        if cancelled.load(Ordering::Acquire) || inner.disconnected.load(Ordering::Acquire) {
            break;
        }
        if outcome.failed {
            consecutive_failures = consecutive_failures.saturating_add(1);
            publish_status(
                &inner,
                &key,
                &StreamStatus {
                    session_id: key.session_id.clone(),
                    state: state_after(consecutive_failures),
                    http_status: outcome.http_status,
                    attempt: consecutive_failures,
                },
            );
        } else {
            consecutive_failures = 0;
        }
        tokio::time::sleep(backoff.next_delay(outcome.frames)).await;
    }
}

async fn read_stream_once(
    inner: &Arc<ClientInner>,
    key: &SubscriptionKey,
    after: u64,
    cancelled: &Arc<AtomicBool>,
    attempt: u32,
) -> PassOutcome {
    let failure = |http_status: Option<u16>, frames: u64| PassOutcome {
        frames,
        http_status,
        failed: true,
    };
    let url = match session_events_url(&inner.base_url, &key.session_id, after) {
        Ok(url) => url,
        Err(_) => return failure(None, 0),
    };
    let mut request = Request::get(url)
        .header("Accept", "text/event-stream")
        .cancel(CancelToken::from_flag(Arc::clone(cancelled)));
    if !inner.token.is_empty() {
        request = request.bearer(&inner.token);
    }
    let response = match inner.http.stream_any(&request).await {
        Ok(response) => response,
        Err(_) => return failure(None, 0),
    };
    if !(200..300).contains(&response.status) {
        return failure(Some(response.status), 0);
    }
    publish_status(
        inner,
        key,
        &StreamStatus {
            session_id: key.session_id.clone(),
            state: StreamState::Connected,
            http_status: Some(response.status),
            attempt,
        },
    );

    let mut events = response
        .sse_with_limits(MAX_FRAME_BYTES, MAX_FRAME_BYTES)
        .eof_policy(rightkit_http::EofPolicy::Deliver);
    let mut frames: u64 = 0;
    loop {
        let next = match tokio::time::timeout(IDLE_TIMEOUT, events.next()).await {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(_elapsed) => {
                return PassOutcome {
                    frames,
                    http_status: None,
                    failed: true,
                };
            }
        };
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let sse = match next {
            Ok(sse) => sse,
            Err(HttpError::Cancelled) => break,
            Err(_) => return failure(None, frames),
        };
        frames += 1;
        let value = decode_sse_data(&sse.data);
        match inner
            .wire
            .classify(&sse.event, sse.id.as_deref(), &sse.data)
        {
            Classified::Resync { .. } => {
                if let Some(value) = value {
                    let seq = value
                        .get("seq")
                        .or_else(|| value.get("sequence"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    if let Some(event) =
                        decode_event(&key.session_id, &key.runtime_id, value, seq, None)
                    {
                        publish(inner, key, event);
                    }
                }
                break;
            }
            Classified::Event { seq, epoch, .. } => {
                let Some(value) = value else { continue };
                let Some(event) =
                    decode_event(&key.session_id, &key.runtime_id, value, seq, epoch.clone())
                else {
                    continue;
                };
                match cursor_handle(inner, key).admit(epoch.as_deref(), seq) {
                    Admission::Duplicate => continue,
                    Admission::Admitted | Admission::EpochReset => publish(inner, key, event),
                }
            }
            Classified::Ignore => continue,
        }
    }
    PassOutcome {
        frames,
        http_status: None,
        failed: false,
    }
}

/// The state of a session's stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamState {
    Connected,
    Reconnecting,
    Failed,
}

/// A status change of a session's stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamStatus {
    pub session_id: String,
    pub state: StreamState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub attempt: u32,
}

fn state_after(consecutive_failures: u32) -> StreamState {
    match consecutive_failures {
        0 => StreamState::Connected,
        n if n >= FAILED_AFTER_ATTEMPTS => StreamState::Failed,
        _ => StreamState::Reconnecting,
    }
}

struct PassOutcome {
    frames: u64,
    http_status: Option<u16>,
    failed: bool,
}

fn status_event(key: &SubscriptionKey, status: &StreamStatus) -> SequencedEvent {
    SequencedEvent {
        session_id: key.session_id.clone(),
        runtime_id: key.runtime_id.clone(),
        epoch: String::new(),
        sequence: 0,
        event: serde_json::json!({
            "$kind": STATUS_KIND,
            "sessionId": status.session_id,
            "state": status.state,
            "httpStatus": status.http_status,
            "attempt": status.attempt,
        }),
    }
}

/// The connection status an event carries, when it is one of the transport's own status events
/// rather than a daemon event.
pub fn stream_status(event: &SequencedEvent) -> Option<StreamStatus> {
    if event.event.get("$kind").and_then(Value::as_str) != Some(STATUS_KIND) {
        return None;
    }
    let state = match event.event.get("state").and_then(Value::as_str)? {
        "connected" => StreamState::Connected,
        "reconnecting" => StreamState::Reconnecting,
        "failed" => StreamState::Failed,
        _ => return None,
    };
    Some(StreamStatus {
        session_id: event.session_id.clone(),
        state,
        http_status: event
            .event
            .get("httpStatus")
            .and_then(Value::as_u64)
            .and_then(|status| u16::try_from(status).ok()),
        attempt: event
            .event
            .get("attempt")
            .and_then(Value::as_u64)
            .and_then(|attempt| u32::try_from(attempt).ok())
            .unwrap_or(0),
    })
}

fn publish_status(inner: &Arc<ClientInner>, key: &SubscriptionKey, status: &StreamStatus) {
    if let Some(subscription) = lock_recover(&inner.subscriptions).get(key) {
        if let Err(error) = subscription.sender.send(status_event(key, status)) {
            eprintln!("[stream] send failed and was ignored: {error:?}");
        }
    }
}

fn publish(inner: &Arc<ClientInner>, key: &SubscriptionKey, event: SequencedEvent) {
    let subscriptions = lock_recover(&inner.subscriptions);
    if let Some(subscription) = subscriptions.get(key) {
        if let Err(error) = subscription.sender.send(event) {
            eprintln!("[stream] send failed and was ignored: {error:?}");
        }
    } else {
        let mut pending = lock_recover(&inner.pending_events);
        let buffered = pending.entry(key.clone()).or_default();
        buffered.push_back(event);
        while buffered.len() > MAX_BUFFERED_EVENTS_PER_RUNTIME {
            buffered.pop_front();
        }
    }
}

fn cursor_handle(inner: &Arc<ClientInner>, key: &SubscriptionKey) -> CursorHandle {
    lock_recover(&inner.cursors)
        .entry(key.clone())
        .or_insert_with(|| CursorHandle::new(EpochCursor::new(Some(0), None)))
        .clone()
}

fn decode_event(
    session_id: &str,
    runtime_id: &str,
    value: Value,
    sequence: u64,
    epoch: Option<String>,
) -> Option<SequencedEvent> {
    let value_session_id = value
        .get("sessionId")
        .or_else(|| value.get("session_id"))
        .and_then(Value::as_str)
        .unwrap_or(session_id);
    if value_session_id != session_id {
        return None;
    }
    let value_runtime_id = value
        .get("runtimeId")
        .or_else(|| value.get("runtime_id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !runtime_id.is_empty() && !value_runtime_id.is_empty() && value_runtime_id != runtime_id {
        return None;
    }
    Some(SequencedEvent {
        session_id: session_id.to_owned(),
        runtime_id: value_runtime_id.to_owned(),
        epoch: epoch.unwrap_or_default(),
        sequence,
        event: value,
    })
}

fn normalize_address(address: &str) -> Result<String, TransportError> {
    let normalized = if address.starts_with("http://") || address.starts_with("https://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    let mut url = Url::parse(&normalized)
        .map_err(|error| TransportError::InvalidAddress(error.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(TransportError::InvalidAddress(
            "daemon address must use http or https and include a host".into(),
        ));
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string().trim_end_matches('/').to_owned())
}

fn session_events_url(base_url: &str, session_id: &str, after: u64) -> Result<String, String> {
    let mut url = Url::parse(base_url).map_err(|error| error.to_string())?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "daemon address cannot be a base URL".to_owned())?;
        segments.push("sessions").push(session_id).push("events");
    }
    url.query_pairs_mut()
        .append_pair("after", &after.to_string());
    Ok(url.to_string())
}

fn decode_sse_data(data: &str) -> Option<Value> {
    serde_json::from_str(data).ok()
}

fn lock_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
