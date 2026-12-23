#![cfg(unix)]

use super::*;

fn sh(script: &str, timeout: Duration) -> AppleHelper {
    AppleHelper::new("/bin/sh")
        .args(["-c", script])
        .timeout(timeout)
}

/// Run `f` on its own thread and fail the test, rather than hang it, if it outlives `limit`.
fn within<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit)
        .expect("the helper call outlived every deadline it was given")
}

#[test]
fn a_helper_that_never_reads_stdin_cannot_block_a_large_request() {
    // 1 MiB is far beyond a pipe's buffer, so the write blocks until the helper reads.
    let secret = Secret::from_string("x".repeat(1 << 20));
    let outcome = within(Duration::from_secs(20), move || {
        sh("exec sleep 30", Duration::from_millis(300)).write(Scope::Device, "acct", &secret)
    });
    assert!(
        matches!(
            outcome,
            Err(Error::Timeout {
                op: "apple_helper",
                ..
            })
        ),
        "{outcome:?}"
    );
}

#[test]
fn a_helper_that_closes_stdout_but_stays_alive_cannot_block_the_final_wait() {
    let started = Instant::now();
    let outcome = within(Duration::from_secs(20), || {
        // Reads the request, closes stdout (no reply), then lingers.
        sh(
            "cat >/dev/null; exec 1>&-; sleep 20",
            Duration::from_secs(10),
        )
        .status()
    });
    assert!(
        matches!(outcome, Err(Error::Helper(_))),
        "an empty reply is an invalid response, not a timeout: {outcome:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "the call waited for the lingering helper: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_well_behaved_helper_still_answers() {
    let answer = within(Duration::from_secs(20), || {
        sh(
            "cat >/dev/null; printf '%s\\n' '{\"ok\":true,\"exists\":true}'",
            Duration::from_secs(10),
        )
        .exists(Scope::Device, "acct")
    });
    assert_eq!(answer, Ok(true));
}

#[test]
fn a_failed_call_kills_and_reaps_the_helper() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let helper = AppleHelper::new("/bin/sh")
        .args(["-c", "echo $$ > \"$1\"; exec sleep 30", "sh"])
        .args([pid_file.as_os_str()])
        .timeout(Duration::from_millis(500));
    let outcome = within(Duration::from_secs(20), move || {
        helper.exists(Scope::Device, "acct")
    });
    assert!(matches!(outcome, Err(Error::Timeout { .. })), "{outcome:?}");
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(!alive, "helper {} is still running", pid.trim());
}

/// The wire requests for the two scope-changing calls, and the reading of `copied`.
#[test]
fn scope_changing_calls_send_the_documented_command_and_read_copied() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("req");
    let script = "cat > \"$1\"; printf '%s\\n' \"$2\"";
    let run = |reply: &str, f: &dyn Fn(&AppleHelper) -> Result<bool>| {
        let helper = AppleHelper::new("/bin/sh")
            .args(["-c", script, "sh"])
            .args([log.as_os_str(), std::ffi::OsStr::new(reply)])
            .timeout(Duration::from_secs(10));
        let out = f(&helper);
        (out, std::fs::read_to_string(&log).unwrap())
    };
    let (out, req) = run("{\"ok\":true,\"copied\":true}", &|h| {
        h.copy_synced_to_device_only("acct")
    });
    assert_eq!(out, Ok(true));
    let v: Value = serde_json::from_str(req.lines().next().unwrap()).unwrap();
    assert_eq!(v["command"], "copy_synced_to_device_only");
    assert_eq!(v["account"], "acct");
    let (out, _) = run("{\"ok\":true,\"copied\":false}", &|h| {
        h.copy_synced_to_device_only("acct")
    });
    assert_eq!(out, Ok(false));
    let (out, req) = run("{\"ok\":true}", &|h| {
        h.delete_everywhere("acct").map(|()| true)
    });
    assert_eq!(out, Ok(true));
    let v: Value = serde_json::from_str(req.lines().next().unwrap()).unwrap();
    assert_eq!(v["command"], "delete_everywhere");
    assert_eq!(v["account"], "acct");
}
