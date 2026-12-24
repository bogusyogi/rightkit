//! One request and one answer over a paired stream: the JSON line form, the length-prefixed form,
//! and a call with an overall deadline and one redial. Who may call, the method names, the protocol
//! names and the waits are the host's.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SendError};
use std::time::Duration;

use rightkit_device_link_core::host_support::read_request;
use rightkit_sidecar::FrameError;
use serde_json::{Value, json};

use crate::endpoint::{BlockingStream, SyncMesh};

/// A stream whose reads and writes can be bounded.
pub trait Timed {
    fn wait_each(&self, wait: Duration);
}

impl Timed for BlockingStream {
    fn wait_each(&self, wait: Duration) {
        self.control().set_timeout(wait);
    }
}

impl Timed for std::net::TcpStream {
    fn wait_each(&self, wait: Duration) {
        let _ = self.set_read_timeout(Some(wait));
        let _ = self.set_write_timeout(Some(wait));
    }
}

/// The other side's refusal, as its answer carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

pub fn ok_answer(result: Value) -> Value {
    json!({ "ok": true, "result": result })
}

pub fn refusal_answer(code: &str, message: &str, retryable: bool) -> Value {
    json!({ "ok": false, "code": code, "message": message, "retryable": retryable })
}

/// The result or the refusal in an answer. Anything without `"ok": true` is a refusal.
pub fn read_answer(value: &Value) -> Result<Value, Refused> {
    if value["ok"].as_bool() == Some(true) {
        Ok(value["result"].clone())
    } else {
        Err(Refused {
            code: value["code"].as_str().unwrap_or("refused").to_string(),
            message: value["message"].as_str().unwrap_or("").to_string(),
            retryable: value["retryable"].as_bool().unwrap_or(false),
        })
    }
}

#[derive(Debug)]
pub enum LineFailure {
    /// The request was not written in full.
    Send(String),
    /// The stream failed while the answer was read.
    Receive(String),
    /// The answer was not one JSON line, or the stream closed before one.
    Unreadable,
    Refused(Refused),
}

/// Write `request` as one line and read the one line that answers it.
pub fn exchange_line<S: Read + Write>(
    stream: &mut S,
    request: &Value,
    send_max: usize,
    read_max: u64,
) -> Result<Value, LineFailure> {
    rightkit_sidecar::write_json_line_flush(&mut *stream, request, send_max).map_err(|error| {
        LineFailure::Send(match error {
            FrameError::Io(error) => error.to_string(),
            other => other.to_string(),
        })
    })?;
    match read_request(stream, read_max) {
        Ok(Some(value)) => read_answer(&value).map_err(LineFailure::Refused),
        Err(FrameError::Io(error)) => Err(LineFailure::Receive(error.to_string())),
        Ok(None) | Err(_) => Err(LineFailure::Unreadable),
    }
}

/// The first line of an incoming stream: `Err(())` is a line that cannot be read as a request (the
/// host answers it), `None` a stream with nothing to answer.
pub fn read_line_request<S: Read>(stream: &mut S, max: u64) -> Option<Result<Value, ()>> {
    match read_request(stream, max) {
        Ok(Some(request)) => Some(Ok(request)),
        Ok(None) => None,
        Err(FrameError::Json(_) | FrameError::TooLarge { .. } | FrameError::InvalidUtf8 { .. }) => {
            Some(Err(()))
        }
        Err(_) => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum AnswerWrite {
    Sent,
    /// The caller had stopped listening.
    Unread(io::ErrorKind),
    /// The first 200 characters of what went wrong.
    Failed(String),
}

pub fn write_answer<S: Write>(stream: &mut S, answer: &Value, max: usize) -> AnswerWrite {
    let Err(error) = rightkit_sidecar::write_json_line_flush(stream, answer, max) else {
        return AnswerWrite::Sent;
    };
    if let FrameError::Io(error) = &error {
        use io::ErrorKind::{
            BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected, TimedOut, UnexpectedEof,
            WouldBlock,
        };
        if matches!(
            error.kind(),
            BrokenPipe
                | ConnectionAborted
                | ConnectionReset
                | NotConnected
                | TimedOut
                | UnexpectedEof
                | WouldBlock
        ) {
            return AnswerWrite::Unread(error.kind());
        }
    }
    let mut why = format!("{error:?}");
    why.truncate(why.char_indices().nth(200).map_or(why.len(), |(at, _)| at));
    AnswerWrite::Failed(why)
}

/// Write one length-prefixed request and read the length-prefixed answer. `None`: no answer.
pub fn exchange_frame<S: Read + Write>(stream: &mut S, body: &[u8], max: usize) -> Option<Vec<u8>> {
    rightkit_sidecar::length_prefixed::write_frame_bytes(&mut *stream, body, max).ok()?;
    stream.flush().ok()?;
    rightkit_sidecar::length_prefixed::read_frame_bytes(stream, max)
        .ok()
        .flatten()
}

const IDLE: u8 = 0;
const WRITTEN: u8 = 1;
const CANCELLED: u8 = 2;

/// Whether a call's request has been written, or the caller gave up before it was.
#[derive(Debug, Default)]
pub struct CallMark(AtomicU8);

impl CallMark {
    /// Take the right to write. False once the caller gave up with nothing written.
    pub fn claim(&self) -> bool {
        !matches!(
            self.0
                .compare_exchange(IDLE, WRITTEN, Ordering::SeqCst, Ordering::SeqCst),
            Err(CANCELLED)
        )
    }

    pub fn written(&self) -> bool {
        self.0.load(Ordering::SeqCst) == WRITTEN
    }

    /// Give up. True if the request had already been written.
    fn cancel(&self) -> bool {
        self.0
            .compare_exchange(IDLE, CANCELLED, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallFailed {
    pub code: String,
    pub message: String,
    pub may_have_arrived: bool,
}

impl CallFailed {
    pub fn new(code: &str, message: impl Into<String>, may_have_arrived: bool) -> CallFailed {
        CallFailed {
            code: code.to_string(),
            message: message.into(),
            may_have_arrived,
        }
    }
}

/// Where and how one call goes.
#[derive(Clone, Copy)]
pub struct Route<'a> {
    pub mesh: &'a SyncMesh,
    pub endpoint: &'a [u8; 32],
    pub alpn: &'a [u8],
    pub dial_wait: Duration,
    pub send_max: usize,
    pub read_max: u64,
}

/// One attempt of a `{method, params}` call, each read and write bounded by `call_wait`.
pub fn call_once(
    route: Route<'_>,
    method: &str,
    params: &Value,
    mark: &CallMark,
    call_wait: Duration,
) -> Result<Value, CallFailed> {
    let mut stream = route
        .mesh
        .open_stream(route.endpoint, route.alpn, route.dial_wait)
        .map_err(|e| CallFailed::new("host_unreachable", e.to_string(), false))?;
    stream.control().set_timeout(call_wait);
    let request = json!({ "method": method, "params": params });
    if !mark.claim() {
        return Err(CallFailed::new(
            "dial_timeout",
            "the call was cancelled; nothing was sent",
            false,
        ));
    }
    exchange_line(&mut stream, &request, route.send_max, route.read_max).map_err(|failure| {
        match failure {
            LineFailure::Send(detail) => CallFailed::new("request_failed", detail, true),
            LineFailure::Receive(_) | LineFailure::Unreadable => {
                CallFailed::new("request_failed", "the device answered unreadably", true)
            }
            LineFailure::Refused(refused) => CallFailed::new(&refused.code, refused.message, false),
        }
    })
}

/// How long the first attempt of a call and its redial may take.
#[derive(Clone, Copy, Debug)]
pub struct RedialWaits {
    pub first: Duration,
    pub redial: Duration,
}

/// What the host does around the attempts of a call.
pub trait RedialWatch {
    type Attempt;
    fn began(&self, redial: bool) -> Self::Attempt;
    fn ended(&self, attempt: Self::Attempt, outcome: &Result<Value, CallFailed>);
    fn before_redial(&self, failure: &CallFailed);
}

/// A call with one redial. Before the redial the shared connection to the peer is dropped.
pub fn call_redialing(
    route: Route<'_>,
    method: &str,
    params: &Value,
    mark: &CallMark,
    waits: RedialWaits,
    watch: &impl RedialWatch,
) -> Result<Value, CallFailed> {
    let attempt = |redial: bool, wait: Duration| {
        let state = watch.began(redial);
        let result = call_once(route, method, params, mark, wait);
        watch.ended(state, &result);
        result
    };
    with_redial(
        mark,
        || attempt(false, waits.first),
        |failure| {
            watch.before_redial(failure);
            route.mesh.forget_shared_key(route.endpoint, route.alpn);
        },
        || attempt(true, waits.redial),
    )
}

/// Ask every `(device id, name)` peer at once and list `{name, <field>}` for each, with an
/// empty `<field>` and `error` for one that failed.
pub fn gather_from_peers(
    peers: &[(String, String)],
    field: &str,
    stopped: &str,
    ask: impl Fn(&str) -> Result<Value, String> + Sync,
) -> Vec<Value> {
    let ask = &ask;
    std::thread::scope(|scope| {
        let asked: Vec<_> = peers
            .iter()
            .map(|(device_id, name)| (name, scope.spawn(move || ask(device_id))))
            .collect();
        asked
            .into_iter()
            .map(|(name, call)| match call.join() {
                Ok(Ok(answer)) => json!({ "name": name, field: answer[field] }),
                Ok(Err(why)) => json!({ "name": name, field: [], "error": why }),
                Err(_) => json!({ "name": name, field: [], "error": stopped }),
            })
            .collect()
    })
}

/// Make the call, and once more if the device was not reached or did not answer. The second
/// failure says "may have arrived" if either attempt may have. `before_redial` sees the first
/// failure.
pub fn with_redial<T>(
    mark: &CallMark,
    first: impl FnOnce() -> Result<T, CallFailed>,
    before_redial: impl FnOnce(&CallFailed),
    second: impl FnOnce() -> Result<T, CallFailed>,
) -> Result<T, CallFailed> {
    match first() {
        Err(failure) if matches!(failure.code.as_str(), "host_unreachable" | "request_failed") => {
            let first_may_have_arrived = failure.may_have_arrived || mark.written();
            before_redial(&failure);
            second().map_err(|mut second| {
                second.may_have_arrived |= first_may_have_arrived;
                second
            })
        }
        other => other,
    }
}

type Outcome<T> = Result<T, CallFailed>;

/// Run `work` on its own thread and wait at most `total` for it. `unsent` runs when the wait ended
/// with nothing written; `late` receives the hand-over of a result nobody waited for any longer.
pub fn within<T: Send + 'static>(
    thread_name: &str,
    total: Duration,
    work: impl FnOnce(&CallMark) -> Outcome<T> + Send + 'static,
    unsent: impl FnOnce(),
    late: impl FnOnce(Result<(), SendError<Outcome<T>>>) + Send + 'static,
) -> Outcome<T> {
    let mark = Arc::new(CallMark::default());
    let (done, answer) = mpsc::channel();
    let spawned = {
        let mark = Arc::clone(&mark);
        std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || late(done.send(work(&mark))))
    };
    if let Err(e) = spawned {
        return Err(CallFailed::new("call_failed", e.to_string(), false));
    }
    match answer.recv_timeout(total) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => {
            let sent = mark.cancel();
            if !sent {
                unsent();
            }
            Err(if sent {
                CallFailed::new(
                    "answer_timeout",
                    format!(
                        "the request was sent and no answer came within {} s",
                        total.as_secs()
                    ),
                    true,
                )
            } else {
                CallFailed::new(
                    "dial_timeout",
                    format!(
                        "could not open a stream to the computer within {} s; nothing was sent",
                        total.as_secs()
                    ),
                    false,
                )
            })
        }
        Err(RecvTimeoutError::Disconnected) => Err(CallFailed::new(
            "call_failed",
            "the chat call stopped unexpectedly",
            mark.written(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redial_keeps_may_have_arrived_of_the_first_attempt() {
        let mark = CallMark::default();
        assert!(mark.claim());
        let mut seen = None;
        let outcome: Result<(), _> = with_redial(
            &mark,
            || Err(CallFailed::new("request_failed", "x", true)),
            |first| seen = Some(first.code.clone()),
            || Err(CallFailed::new("host_unreachable", "y", false)),
        );
        assert!(outcome.unwrap_err().may_have_arrived);
        assert_eq!(seen.as_deref(), Some("request_failed"));
    }

    #[test]
    fn a_refusal_is_not_redialled() {
        let outcome: Result<(), _> = with_redial(
            &CallMark::default(),
            || Err(CallFailed::new("forbidden", "no", false)),
            |_| unreachable!(),
            || unreachable!(),
        );
        assert_eq!(outcome.unwrap_err().code, "forbidden");
    }

    #[test]
    fn giving_up_before_the_write_cancels_it() {
        let (release, held) = mpsc::channel::<()>();
        let (claimed, seen) = mpsc::channel::<bool>();
        let mut unsent = false;
        let outcome: Result<(), _> = within(
            "within-test",
            Duration::from_millis(20),
            move |mark| {
                let _ = held.recv();
                let _ = claimed.send(mark.claim());
                Ok(())
            },
            || unsent = true,
            |_| {},
        );
        assert_eq!(outcome.unwrap_err().code, "dial_timeout");
        assert!(unsent);
        release.send(()).unwrap();
        assert!(!seen.recv().unwrap());
    }

    #[test]
    fn answers_are_read_as_results_or_refusals() {
        assert_eq!(read_answer(&ok_answer(json!(1))), Ok(json!(1)));
        let refused = read_answer(&refusal_answer("busy", "later", true)).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.retryable), ("busy", true));
        assert_eq!(read_answer(&json!({})).unwrap_err().code, "refused");
    }
}
