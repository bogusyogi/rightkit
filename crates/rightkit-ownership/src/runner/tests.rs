#![cfg(unix)]

use std::fs;

use super::*;

fn fake_worker(dir: &Path, body: &str) -> PathBuf {
    fs::write(dir.join(WORKER_FILE), format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::write(dir.join(MANIFEST_FILE), "{}").unwrap();
    dir.to_path_buf()
}

fn run_fake(body: &str, timeout: Duration, limit: usize) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let root = fake_worker(dir.path(), body);
    let runner = ProcessScanRunner {
        node: PathBuf::from("/bin/sh"),
        max_output_bytes: limit,
        scanner_root: None,
    };
    runner.run(&ScanRequest {
        scanner_root: &root,
        scan_root: "/repo",
        timeout,
        inputs_only: true,
    })
}

#[test]
fn worker_stdout_json_is_returned_verbatim() {
    let value = run_fake(
        r#"printf '%s' '{"complete":true,"args":"ok"}'"#,
        Duration::from_secs(10),
        MAX_OUTPUT_BYTES,
    );
    assert_eq!(value, json!({"complete": true, "args": "ok"}));
}

#[test]
fn worker_nonzero_exit_reports_trimmed_stderr() {
    let value = run_fake(
        "echo boom >&2; exit 3",
        Duration::from_secs(10),
        MAX_OUTPUT_BYTES,
    );
    assert_eq!(value, json!({"error": "boom"}));
}

#[test]
fn worker_silent_nonzero_exit_reports_code() {
    let value = run_fake("exit 7", Duration::from_secs(10), MAX_OUTPUT_BYTES);
    assert_eq!(value, json!({"error": "scanner exited 7"}));
}

#[test]
fn worker_invalid_json_is_refused() {
    let value = run_fake("printf nope", Duration::from_secs(10), MAX_OUTPUT_BYTES);
    assert!(value["error"]
        .as_str()
        .unwrap()
        .starts_with("scanner returned invalid JSON"));
}

#[test]
fn worker_exceeding_deadline_is_killed() {
    let started = Instant::now();
    let value = run_fake("sleep 5", Duration::from_millis(200), MAX_OUTPUT_BYTES);
    assert_eq!(value, json!({"error": "scan exceeded 200 ms"}));
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn worker_output_over_cap_is_refused() {
    let value = run_fake("printf '%0200d' 0", Duration::from_secs(10), 10);
    assert_eq!(value, json!({"error": "scanner output exceeded 10 bytes"}));
}

#[test]
fn missing_node_reports_start_failure() {
    let dir = tempfile::tempdir().unwrap();
    let runner = ProcessScanRunner::new(dir.path().join("no-such-node"));
    let value = runner.run(&ScanRequest {
        scanner_root: dir.path(),
        scan_root: "/repo",
        timeout: Duration::from_secs(5),
        inputs_only: false,
    });
    assert!(value["error"]
        .as_str()
        .unwrap()
        .starts_with("scanner failed to start"));
}
