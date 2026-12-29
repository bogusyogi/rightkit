//! The read-only worker's command set without a transport: request events, limits, and the
//! bounded child (deadline, response cap, spawn failure).
#![cfg(feature = "service")]

use rightkit_job_queue::read_worker::{Fit, Limits, Operations, ReadWorker, WorkerNames};
use rightkit_job_queue::{CommandSet, JobError, JobResult, Sink};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Answer = Result<Value, JobError>;

const NAMES: WorkerNames = WorkerNames {
    service: "fixture-worker",
    app: "fixture-cli",
    role: "fixture-worker",
    rank: 10,
    version: "1.0.0",
    methods: &["status", "scan"],
    child_args: &["worker", "exec-op"],
};

fn operations() -> Operations {
    Box::new(|_: &str, _: &Value, fit: Fit| -> JobResult<Value> { fit.plain(json!({})) })
}

fn call(worker: &ReadWorker, method: &str, params: Value) -> Answer {
    let ignore: Sink = Arc::new(|_| {});
    worker.call(method, &params, false, &ignore)
}

fn code(answer: &Answer) -> &str {
    match answer {
        Err(error) => &error.code,
        Ok(value) => panic!("expected error, got {value:?}"),
    }
}

#[test]
fn events_follow_request_lifecycle() {
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    let collected = events.clone();
    let sink: Sink = Arc::new(move |event| collected.lock().unwrap().push(event));
    let worker = ReadWorker::new(NAMES, Limits::default(), operations());
    worker.call("status", &Value::Null, false, &sink).unwrap();
    let refused = worker
        .call("cleanup", &Value::Null, false, &sink)
        .unwrap_err();
    assert_eq!(refused.code, "unsupported_operation");

    let events = events.lock().unwrap();
    assert_eq!(
        *events,
        vec![
            json!({"op": "status", "phase": "started"}),
            json!({"op": "status", "phase": "completed"}),
            json!({"op": "cleanup", "phase": "started"}),
            json!({"op": "cleanup", "phase": "failed", "error": "unsupported_operation"}),
        ]
    );
}

#[test]
fn limits_expose_idle_and_transport_bounds() {
    let limits = Limits {
        idle_exit: std::time::Duration::from_secs(7),
        transport_wait: std::time::Duration::from_secs(3),
        ..Limits::default()
    };
    assert_eq!(
        ReadWorker::new(NAMES, limits, operations()).limits(),
        limits
    );
}

#[test]
fn exec_op_spawn_failure_is_typed() {
    let worker = ReadWorker::bounded(
        NAMES,
        Limits::default(),
        operations(),
        PathBuf::from("/nonexistent/fixture-does-not-exist"),
    );
    let answer = call(&worker, "status", Value::Null);
    assert_eq!(code(&answer), "internal");
}

/// An executable script in `dir` standing in for the child; it ignores its arguments.
#[cfg(unix)]
fn script(dir: &tempfile::TempDir, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.path().join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn blocked_stdin_child_is_killed_at_deadline() {
    let dir = tempfile::tempdir().unwrap();
    // Hangs without ever reading stdin.
    let exe = script(&dir, "hang.sh", "#!/bin/sh\nexec sleep 600\n");
    // Larger than any pipe buffer, so the stdin write can only complete if
    // the child reads — this one never does. The op_deadline, not the pipe,
    // must bound the call.
    let limits = Limits {
        max_request_bytes: 1024 * 1024,
        op_deadline: std::time::Duration::from_millis(300),
        ..Limits::default()
    };
    let worker = ReadWorker::bounded(NAMES, limits, operations(), exe);
    let start = std::time::Instant::now();
    let answer = call(
        &worker,
        "scan",
        json!({"roots": ["/"], "pad": "x".repeat(512 * 1024)}),
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(5),
        "blocked stdin escaped the deadline"
    );
    assert_eq!(code(&answer), "timeout");
}

#[cfg(unix)]
#[test]
fn flooding_stdout_is_capped_and_killed() {
    let dir = tempfile::tempdir().unwrap();
    // Floods stdout (and stderr, which the worker discards) forever.
    let exe = script(&dir, "flood.sh", "#!/bin/sh\nwhile :; do printf 'stdout-flood-01234567890123456789\\n'; printf 'stderr-flood-01234567890123456789\\n' >&2; done\n");
    let limits = Limits {
        max_response_bytes: 4096,
        op_deadline: std::time::Duration::from_secs(10),
        ..Limits::default()
    };
    let worker = ReadWorker::bounded(NAMES, limits, operations(), exe);
    let start = std::time::Instant::now();
    let answer = call(&worker, "status", Value::Null);
    // Overflow kills the child well before the 10s op deadline.
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(code(&answer), "internal");
}
