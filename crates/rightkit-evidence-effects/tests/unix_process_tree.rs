#![cfg(unix)]

use std::collections::BTreeMap;

use rightkit_evidence_effects::{platform::unix::UnixProcess, PlatformProcess, ProcessLaunch};
use tokio_util::sync::CancellationToken;

fn launch(executable: &str, args: &[&str]) -> ProcessLaunch {
    ProcessLaunch {
        executable: executable.into(),
        args: args.iter().map(|value| (*value).into()).collect(),
        cwd: "/tmp".into(),
        environment: BTreeMap::new(),
        stdout_limit: 1024,
        stderr_limit: 1024,
        timeout_ms: 1000,
        termination_grace_ms: 2,
        cancellation: CancellationToken::new(),
    }
}

#[tokio::test]
async fn captures_direct_output_and_reaps_child() {
    let output = UnixProcess::new()
        .run(launch("/usr/bin/printf", &["hello"]))
        .await
        .expect("direct process should spawn");

    assert_eq!(output.stdout, b"hello");
    assert!(output.stderr.is_empty());
    assert_eq!(output.exit_code, Some(0));
    assert!(output.process_tree.started);
    assert!(output.process_tree.reaped);
}

#[tokio::test]
async fn output_cap_terminates_process() {
    let mut request = launch("/bin/sh", &["-c", "while :; do printf 123456789; done"]);
    request.stdout_limit = 3;
    let output = UnixProcess::new()
        .run(request)
        .await
        .expect("direct process should spawn");

    assert_eq!(output.stdout, b"123");
    assert!(output.output_limited);
    assert!(output.process_tree.terminated);
    assert!(output.process_tree.reaped);
}

#[tokio::test]
async fn cancellation_uses_process_group_cleanup() {
    let request = launch("/bin/sleep", &["30"]);
    request.cancellation.cancel();
    let output = UnixProcess::new()
        .run(request)
        .await
        .expect("direct process should spawn");

    assert!(output.cancelled);
    assert!(output.process_tree.terminated);
    assert!(output.process_tree.reaped);
}

#[tokio::test]
async fn timeout_reaps_direct_child_after_grace() {
    let mut request = launch("/bin/sleep", &["30"]);
    request.timeout_ms = 1;
    let output = UnixProcess::new()
        .run(request)
        .await
        .expect("direct process should spawn");

    assert!(output.timed_out);
    assert!(output.process_tree.terminated);
    assert!(output.process_tree.reaped);
}

#[tokio::test]
async fn timeout_hard_kills_process_group_with_grandchild() {
    let mut request = launch("/bin/sh", &["-c", "sleep 30 & wait"]);
    request.timeout_ms = 1;
    let output = UnixProcess::new()
        .run(request)
        .await
        .expect("direct process should spawn");

    assert!(output.timed_out);
    assert!(output.process_tree.hard_killed);
    assert!(output.process_tree.reaped);
}

#[tokio::test]
async fn normal_exit_cleans_grandchild_process_group() {
    let output = UnixProcess::new()
        .run(launch("/bin/sh", &["-c", "sleep 30 & exit 0"]))
        .await
        .expect("direct process should spawn");

    assert_eq!(output.exit_code, Some(0));
    assert!(output.process_tree.reaped);
    assert!(output.process_tree.detail.is_some());
}

#[tokio::test]
async fn a_descendant_in_its_own_session_does_not_hold_run_open() {
    // The grandchild leaves the process group and keeps stdout; the group cleanup cannot reach it.
    let script = "use POSIX; $| = 1; print 'started'; if (fork) { sleep 1; exit 0 } POSIX::setsid(); sleep 30";
    let mut request = launch("/usr/bin/perl", &["-e", script]);
    request.timeout_ms = 20_000;
    let process = UnixProcess::new();
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), process.run(request))
        .await
        .expect("run must return while the descendant still holds the pipe")
        .expect("direct process should spawn");

    assert_eq!(output.stdout, b"started");
    assert_eq!(output.exit_code, Some(0));
}
