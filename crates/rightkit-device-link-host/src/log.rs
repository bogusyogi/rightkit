//! The host's event log. The app's sink is process wide: one computer runs one host.

use std::io;
use std::sync::OnceLock;
use std::sync::mpsc::SendError;

use rightkit_engine_host::host::{self, LogSink};
use serde_json::Value;

/// Where the app writes the host's log lines.
#[derive(Clone, Copy)]
pub struct HostLog {
    pub info: fn(&str, Value),
    pub warn: fn(&str, Value),
    pub error: fn(&str, Value),
}

static LOG: OnceLock<HostLog> = OnceLock::new();

/// Install the app's sink. The first one stays.
pub(crate) fn install(log: HostLog) {
    LOG.get_or_init(|| log);
}

pub(crate) fn info(event: &str, fields: Value) {
    if let Some(log) = LOG.get() {
        (log.info)(event, fields);
    }
}

pub(crate) fn warn(event: &str, fields: Value) {
    if let Some(log) = LOG.get() {
        (log.warn)(event, fields);
    }
}

pub(crate) fn error(event: &str, fields: Value) {
    if let Some(log) = LOG.get() {
        (log.error)(event, fields);
    }
}

struct Sink;

impl LogSink for Sink {
    fn info(event: &str, fields: Value) {
        info(event, fields);
    }

    fn warn(event: &str, fields: Value) {
        warn(event, fields);
    }

    fn error(event: &str, fields: Value) {
        error(event, fields);
    }
}

pub(crate) fn step_failed(event: &str, error: impl std::fmt::Display) {
    host::step_failed::<Sink>(event, error);
}

pub(crate) fn note_io<T>(step: &str, result: io::Result<T>) {
    host::note_io::<Sink, T>(step, result);
}

pub(crate) fn receiver_gone<T>(step: &str, result: Result<(), SendError<T>>) {
    host::receiver_gone::<Sink, T>(step, result);
}

pub(crate) fn thread_ended<T>(step: &str, result: std::thread::Result<T>) {
    host::thread_ended::<Sink, T>(step, result);
}

pub(crate) fn peer_gone(result: io::Result<()>) {
    host::peer_gone::<Sink>(result);
}
