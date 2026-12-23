//! Forced-kill backstop & descendant containment for the host's daemon
//! (DL-012).
//!
//! Termination is RightKit's identity-pinned sweep (`rightkit_child_process::sweep_descendants`
//! plus `AdoptedIdentity::signal`), the same on every platform: descendants leaves first,
//! then the root. A disappeared root alone is never accepted as proof; descendants are part
//! of the contract.
//!
//! `terminate_pid_pinned` adds the exact-process-identity re-check
//! (`rightkit_child_process::AdoptedIdentity::from_recorded_unix_ms` against the recorded
//! start epoch) before every signal, closing the check-then-kill PID-reuse race for
//! `takeover.rs` (DL-002): if the pid's start time no longer matches, the
//! original process is already gone and re-signaling the (possibly reused)
//! pid is skipped.

use std::io;
use std::time::Duration;

/// Grace after `SIGTERM`/graceful signal before escalating to forceful kill.
const TERMINATION_GRACE: Duration = Duration::from_secs(5);
/// Bound to confirm the process/tree is actually gone after a kill.
const TERMINATION_CONFIRM: Duration = Duration::from_secs(1);
/// Allowed gap between a recorded start epoch and the live process's start time.
pub(super) const PIN_TOLERANCE: Duration = Duration::from_millis(2_000);

/// [`terminate_pid`] with an exact-identity re-check against `boot_epoch_ms`
/// immediately before signaling, so a pid recycled between pin and signal is
/// never touched. Used by `takeover.rs`'s stale-owner escalation.
pub(crate) fn terminate_pid_pinned(
    pid: u32,
    boot_epoch_ms: u128,
    forceful: bool,
) -> io::Result<()> {
    use rightkit_child_process::AdoptedIdentity;

    let recorded_ms = u64::try_from(boot_epoch_ms).unwrap_or(u64::MAX);
    let Some(target) = std::num::NonZeroU32::new(pid) else {
        return Ok(());
    };
    match AdoptedIdentity::from_recorded_unix_ms(target, recorded_ms, PIN_TOLERANCE) {
        // Every later signal is pinned to this identity (pid plus start time).
        Ok(Some(root)) => terminate_identity(&root, forceful),
        // Identity no longer matches (or process already gone, or the host reports no
        // start time): treat as already-terminated rather than signal a possibly-reused pid.
        Ok(None) | Err(_) => Ok(()),
    }
}

/// RightKit identity-pinned termination of `root` and its descendants (found through the
/// parent links the host reports, captured before the root is signalled): descendants leaves
/// first, then the root. Unless `forceful`, Unix gives each a graceful signal and
/// `TERMINATION_GRACE` before the forced one; Windows has one way to stop a process, so it
/// is always forced.
fn terminate_identity(
    root: &rightkit_child_process::AdoptedIdentity,
    forceful: bool,
) -> io::Result<()> {
    use rightkit_child_process::{sweep, AdoptedSignal};

    let pid = root.pid();
    let force_now = forceful || cfg!(windows);
    let grace = if force_now {
        Duration::ZERO
    } else {
        TERMINATION_GRACE
    };
    // `sweep_descendants`, with the identities kept so a `failed` entry can be re-checked.
    let mut descendants = root.descendants()?;
    descendants.reverse();
    let report = sweep(&descendants, grace)?;
    if !report.survivors.is_empty() {
        return Err(io::Error::other(format!(
            "process tree {pid} still has descendants after termination: survivors {:?}",
            report.survivors
        )));
    }
    let root_gone = (!force_now && root.quit_gracefully(grace)?) || {
        root.signal(AdoptedSignal::Force)?;
        root.wait_confirmed_gone(TERMINATION_CONFIRM)?
    };
    if !root_gone {
        return Err(io::Error::other(format!(
            "process tree {pid} is still running after termination"
        )));
    }
    // A failed signal is not a survivor by itself: on Windows `TerminateProcess` errors for a
    // process that is already exiting, and a console host leaves with its parent. Only a
    // failed descendant still present once the root is gone is an error.
    let mut still_running = Vec::new();
    for target in descendants
        .iter()
        .filter(|target| report.failed.contains(&target.pid()))
    {
        if !target.wait_confirmed_gone(TERMINATION_CONFIRM)? {
            still_running.push(target.pid());
        }
    }
    if !still_running.is_empty() {
        return Err(io::Error::other(format!(
            "process tree {pid} still has descendants after termination: failed {still_running:?}"
        )));
    }
    Ok(())
}

/// Put the current (daemon) process in a kill-on-close Job Object so every
/// descendant (membrane worker, PTY hosts, shell children) dies with it, even
/// when the daemon itself is force-killed or crashes. Breakaway is allowed
/// explicitly, so the reload replacement daemon (reload.rs, which launches with
/// `CREATE_BREAKAWAY_FROM_JOB`) outlives the old one; everything else stays contained.
/// Best-effort: failure (e.g. an outer job forbidding nesting) is ignored, but
/// recorded so the reload knows whether a non-breakaway child would die with us.
#[cfg(windows)]
pub(crate) fn contain_descendants_in_job() {
    use rightkit_child_process::WindowsJob;
    let contained =
        WindowsJob::contain_current_process_with(WindowsJob::builder().allow_breakaway(true))
            .is_ok();
    SELF_CONTAINED.store(contained, std::sync::atomic::Ordering::SeqCst);
}

/// Whether [`contain_descendants_in_job`] put this process in its kill-on-close job.
#[cfg(windows)]
pub(crate) static SELF_CONTAINED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Unix has no job object to join; containment is per launch instead: every child the engine
/// starts leads its own session and its whole process group is tied to the daemon by RightKit's
/// watchdog (`rightkit_agent_coding_tools::shell::parent_death::tie_group_or_kill`, issues 448 and 500) on Linux
/// and macOS, with `PR_SET_PDEATHSIG` on the direct child as well on Linux.
#[cfg(not(windows))]
pub(crate) fn contain_descendants_in_job() {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start time for a child spawned just now; the pin allows `PIN_TOLERANCE` of slack.
    fn now_unix_ms() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    }

    #[test]
    fn terminate_pid_pinned_skips_stale_identity() {
        // A boot_epoch_ms that cannot match any real process (0) must make
        // the pinned terminate a no-op success rather than signal blind.
        let result = terminate_pid_pinned(999_999, 0, false);
        assert!(result.is_ok());
    }

    /// Real-process descendant-containment proof for DL-012: a `sh` parent
    /// backgrounds a `sleep` descendant, and one termination of the parent
    /// must leave neither alive. A disappeared parent alone is never accepted
    /// as proof; both pids are polled independently after termination.
    #[cfg(unix)]
    #[test]
    fn terminate_group_kills_descendant_process_too() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        use std::time::Instant;

        const POLL_INTERVAL: Duration = Duration::from_millis(50);

        #[allow(clippy::disallowed_methods)]
        let mut parent = Command::new("sh")
            .arg("-c")
            .arg("sleep 30 & echo $!; wait")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sh parent that backgrounds a sleep descendant");
        let started = now_unix_ms();
        let parent_pid = parent.id();

        let mut line = String::new();
        BufReader::new(parent.stdout.take().expect("sh stdout pipe"))
            .read_line(&mut line)
            .expect("read descendant pid");
        let descendant_pid: libc::pid_t = line
            .trim()
            .parse()
            .expect("descendant pid line must be a valid pid");
        assert_eq!(unsafe { libc::kill(descendant_pid, 0) }, 0);

        terminate_pid_pinned(parent_pid, started, false).expect("tree termination must succeed");

        // The parent is this test's own child: reap it (bounded).
        let reap_deadline = Instant::now() + Duration::from_secs(5);
        while parent
            .try_wait()
            .expect("poll parent exit status")
            .is_none()
        {
            assert!(
                Instant::now() < reap_deadline,
                "parent must be gone after tree termination"
            );
            std::thread::sleep(POLL_INTERVAL);
        }
        // The descendant is re-parented once the shell dies and is reaped
        // asynchronously; allow that bounded handoff.
        let gone_deadline = Instant::now() + Duration::from_secs(5);
        while unsafe { libc::kill(descendant_pid, 0) } == 0 {
            assert!(
                Instant::now() < gone_deadline,
                "descendant must be gone after tree termination (no leak)"
            );
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// Windows counterpart of the descendant-containment proof: the outer
    /// shell starts `ping` as its own child process, so terminating the shell
    /// must terminate `ping` too.
    #[cfg(windows)]
    #[test]
    fn terminate_pid_kills_descendant_process_too() {
        use crate::daemon::reload::process_alive;
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;

        #[allow(clippy::disallowed_methods)]
        let mut parent = rightkit_child_process::command_std("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                r#"$child = Start-Process -FilePath "$env:SystemRoot\System32\ping.exe" -ArgumentList @('-n','30','127.0.0.1') -PassThru; [Console]::Out.WriteLine($child.Id); Wait-Process -Id $child.Id"#,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn PowerShell parent that starts a ping descendant");
        let started = now_unix_ms();
        let parent_pid = parent.id();
        let mut line = String::new();
        BufReader::new(parent.stdout.take().expect("PowerShell stdout pipe"))
            .read_line(&mut line)
            .expect("read descendant pid emitted after spawn");
        let descendant_pid = line
            .trim()
            .parse::<u32>()
            .expect("descendant ping.exe pid must be valid");
        assert!(
            process_alive(descendant_pid),
            "descendant must be alive before termination"
        );

        // Release our own handle first: an open `Child` handle keeps the
        // process object queryable after termination.
        drop(parent);

        terminate_pid_pinned(parent_pid, started, false).expect("tree termination must succeed");

        assert!(
            !process_alive(parent_pid),
            "parent must be gone after tree termination"
        );
        assert!(
            !process_alive(descendant_pid),
            "descendant must be gone after tree termination (no leak)"
        );
    }
}
