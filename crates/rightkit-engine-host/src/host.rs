//! What a service engine needs from its process: an event sink, result-to-log helpers and named
//! threads. The host names its log through [`LogSink`].

use std::marker::PhantomData;
use std::sync::Arc;
use std::thread::JoinHandle;

use serde::Serialize;
use serde_json::{json, Value};

/// The host's event log.
pub trait LogSink {
    fn info(event: &str, fields: Value);
    fn warn(event: &str, fields: Value);
    fn error(event: &str, fields: Value);
}

pub type EventSink = Arc<dyn Fn(&str, Value) + Send + Sync>;

pub struct Events<L> {
    sink: EventSink,
    log: PhantomData<fn() -> L>,
}

impl<L> Clone for Events<L> {
    fn clone(&self) -> Self {
        Self {
            sink: self.sink.clone(),
            log: PhantomData,
        }
    }
}

impl<L: LogSink> Events<L> {
    pub fn new(sink: EventSink) -> Self {
        Self {
            sink,
            log: PhantomData,
        }
    }

    pub fn emit<S: Serialize>(&self, name: &str, payload: S) -> Result<(), serde_json::Error> {
        let value = serde_json::to_value(payload)?;
        (self.sink)(name, value);
        Ok(())
    }

    pub fn emit_or_log<S: Serialize>(&self, name: &str, payload: S) {
        if let Err(error) = self.emit(name, payload) {
            L::warn(
                "emit.failed",
                json!({ "event": name, "error": error.to_string() }),
            );
        }
    }
}

pub fn step_failed<L: LogSink>(event: &str, error: impl std::fmt::Display) {
    L::warn(event, json!({ "error": error.to_string() }));
}

pub fn note_io<L: LogSink, T>(step: &str, result: std::io::Result<T>) {
    if let Err(error) = result {
        L::warn(
            "step.failed",
            json!({ "step": step, "kind": error.kind().to_string() }),
        );
    }
}

/// [`note_io`] for a removal: already gone is not a failure.
pub fn gone<L: LogSink>(step: &str, result: std::io::Result<()>) {
    match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => L::warn(
            "step.failed",
            json!({ "step": step, "kind": error.kind().to_string() }),
        ),
        _ => {}
    }
}

pub fn receiver_gone<L: LogSink, T>(step: &str, result: Result<(), std::sync::mpsc::SendError<T>>) {
    if let Err(error) = result {
        L::info(
            "receiver.gone",
            json!({ "step": step, "error": error.to_string() }),
        );
    }
}

pub fn already_set<L: LogSink, T>(step: &str, result: Result<(), T>) {
    if result.is_err() {
        L::info("cell.already_set", json!({ "step": step }));
    }
}

pub fn thread_ended<L: LogSink, T>(step: &str, result: std::thread::Result<T>) {
    if let Err(payload) = result {
        let text = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        L::info("thread.panicked", json!({ "step": step, "error": text }));
    }
}

/// A failed write to a peer, unless the peer had simply gone.
pub fn peer_gone<L: LogSink>(result: std::io::Result<()>) {
    use std::io::ErrorKind::{
        BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected, UnexpectedEof,
    };
    match result {
        Err(error)
            if !matches!(
                error.kind(),
                BrokenPipe | ConnectionAborted | ConnectionReset | NotConnected | UnexpectedEof
            ) =>
        {
            L::warn(
                "step.failed",
                json!({ "step": "peer_write", "kind": error.kind().to_string() }),
            );
        }
        _ => {}
    }
}

/// Starts a thread named `name`; a failure to start is logged.
pub fn spawn_named<L: LogSink, T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<JoinHandle<T>> {
    match std::thread::Builder::new()
        .name(name.to_string())
        .spawn(work)
    {
        Ok(handle) => Some(handle),
        Err(error) => {
            L::error(
                "service.failed",
                json!({"thread": name, "error": error.to_string()}),
            );
            None
        }
    }
}
