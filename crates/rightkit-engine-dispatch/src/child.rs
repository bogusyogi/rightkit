//! The engine child: its identity, a bounded run, and the guard that ends its whole tree. Built on rightkit-child-process
//! (`OwnedCommand`, `AdoptedIdentity`, `OutputCapture`, `StderrTail`). No shell is used and the environment is an
//! explicit allowlist.
//!
//! The identity is recorded as `start` = `<major>:<minor>` (the library's `StartToken`, comparable only on the host
//! that produced it) and `exe` (recorded for a person to read; the library does not compare it). `source` names this
//! encoding; a row recorded by anything else is never killed (`sweep_unverified`). Signals go to the recorded process
//! and to its descendants found by identity, never to a bare unchecked pid and never to a process group.
use std::ffi::OsString;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use rightkit_child_process::{
    sweep, sweep_descendants, AdoptedIdentity, IdentityCheck, OutputCapture, OwnedChild,
    OwnedCommand, ReapOutcome, StartToken, StderrTail, SweepReport, TerminationOptions,
    DEFAULT_ENV_ALLOWLIST,
};

use crate::{DRAIN, KILL_GRACE, OUTPUT_CAP, POLL, REAP_BOUND, STDERR_TAIL_BYTES};

/// The identity encoding recorded on the attempt row.
pub const SOURCE: &str = "rightkit-adopted-v1";

/// What is recorded on the attempt row right after the spawn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineRecord {
    pub pid: Option<u32>,
    pub pgid: Option<u32>,
    pub start: Option<String>,
    pub exe: Option<String>,
    pub source: Option<String>,
}

/// What the recorded pid names now.
pub enum Standing {
    /// The same process as recorded.
    Ours(AdoptedIdentity),
    /// No process has the pid.
    Gone,
    /// The pid names a different process.
    Replaced,
    /// No comparable identity was recorded, or it could not be read; the string says why.
    Unverified(String),
}

/// The identity of a child just spawned (its exec has already happened when `spawn` returns).
pub fn capture_identity(child: &OwnedChild) -> EngineRecord {
    let pid = child.id();
    let identity = NonZeroU32::new(pid).and_then(|p| AdoptedIdentity::capture(p).ok().flatten());
    match identity {
        Some(identity) => {
            let token = identity.start_token();
            EngineRecord {
                pid: Some(pid),
                pgid: None,
                start: Some(format!("{}:{}", token.major, token.minor)),
                exe: identity.exe().map(|p| p.display().to_string()),
                source: Some(SOURCE.to_string()),
            }
        }
        None => EngineRecord {
            pid: Some(pid),
            ..EngineRecord::default()
        },
    }
}

fn parse_token(start: &str) -> Option<StartToken> {
    let (major, minor) = start.split_once(':')?;
    Some(StartToken {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
    })
}

/// Compares the recorded identity with what the pid names now. Only `Ours` may be signalled.
pub fn standing(record: &EngineRecord, pid: u32) -> Standing {
    let Some(non_zero) = NonZeroU32::new(pid) else {
        return Standing::Gone;
    };
    let recorded = match (
        record.source.as_deref(),
        record.start.as_deref().and_then(parse_token),
    ) {
        (Some(SOURCE), Some(token)) => Some(AdoptedIdentity::from_recorded(
            non_zero,
            token,
            record.exe.as_ref().map(PathBuf::from),
        )),
        _ => None,
    };
    let Some(recorded) = recorded else {
        // Nothing comparable was recorded: a missing pid is still a finished one, a live pid is never touched.
        return match AdoptedIdentity::capture(non_zero) {
            Ok(None) => Standing::Gone,
            Ok(Some(_)) => Standing::Unverified(
                "no identity this platform can compare was recorded for the running process"
                    .to_string(),
            ),
            Err(e) => Standing::Unverified(e.to_string()),
        };
    };
    match recorded.verify() {
        Ok(IdentityCheck::Same) => Standing::Ours(recorded),
        Ok(IdentityCheck::Gone) => Standing::Gone,
        Ok(IdentityCheck::Replaced) => Standing::Replaced,
        Err(e) => Standing::Unverified(e.to_string()),
    }
}

/// Stops the descendants of `identity`, then the process itself, each signal identity-checked by the library.
/// `Ok` when everything signalled is gone (or was a different process by then); `Err` says what survived.
pub fn terminate(identity: &AdoptedIdentity, grace: Duration) -> Result<(), String> {
    let below = sweep_descendants(identity, grace)
        .map_err(|e| format!("sweeping the engine's descendants: {e}"))?;
    check(&below)?;
    let own = sweep(std::slice::from_ref(identity), grace)
        .map_err(|e| format!("stopping the engine: {e}"))?;
    check(&own)
}

fn check(report: &SweepReport) -> Result<(), String> {
    if report.survivors.is_empty() && report.failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "processes still running after the forced stop: {:?}; signal failed for: {:?}",
            report.survivors, report.failed
        ))
    }
}

/// Owns the spawned child and terminates its whole tree (bounded) if the function holding it unwinds or returns
/// before a termination was confirmed. A confirmed reap sets `ended`, so the normal paths never kill twice.
struct ChildGuard {
    child: OwnedChild,
    ended: bool,
}

impl ChildGuard {
    fn terminate(&mut self, options: TerminationOptions) -> std::io::Result<ReapOutcome> {
        let result = self
            .child
            .terminate_tree_bounded_with_options(REAP_BOUND, options);
        if matches!(result, Ok(ReapOutcome::Exited(_))) {
            self.ended = true;
        }
        result
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.ended {
            let _ = self.child.terminate_tree_bounded_with_options(
                REAP_BOUND,
                TerminationOptions::default().with_grace(KILL_GRACE),
            );
        }
    }
}

/// How a run ended.
pub enum Ended {
    Exited,
    TimedOut,
    OutputCap,
    WaitFailed(String),
    SpawnFailed(String),
    /// Nothing was started: the brief file could not be written.
    NotStarted(String),
}

/// One finished run of the engine child.
pub struct Execution {
    pub ended: Ended,
    pub exit_code: Option<i32>,
    pub success: bool,
    /// False when the tree could not be confirmed reaped within the bound (the owner's drop still kills it).
    pub reaped: bool,
    pub stdout: Vec<u8>,
    pub stderr_tail: String,
    pub elapsed_ms: u64,
}

/// A run that never started, with the reason.
pub fn spawn_failure(message: String, started: Instant) -> Execution {
    Execution {
        ended: Ended::SpawnFailed(message),
        exit_code: None,
        success: false,
        reaped: true,
        stdout: Vec::new(),
        stderr_tail: String::new(),
        elapsed_ms: elapsed_ms(started),
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Runs `exe args` as an owned child with a bounded wall clock. Never returns while the child's tree lives, except
/// when the tree cannot be reaped within `REAP_BOUND` (`reaped` false).
///
/// Right after the spawn `record` receives the child's identity and must persist it; if it fails the child is
/// terminated and the run is `engine_failed`. A `ChildGuard` terminates the tree on every other early return or
/// unwind after the spawn.
pub fn execute(
    exe: &Path,
    args: &[OsString],
    cwd: &Path,
    timeout: Duration,
    record: &mut dyn FnMut(&EngineRecord) -> Result<(), String>,
) -> Execution {
    let started = Instant::now();
    let mut command = OwnedCommand::new(exe);
    command.env_allowlist(DEFAULT_ENV_ALLOWLIST.iter().copied());
    // The parent-exit tie exists on Linux only (rightkit-child-process: elsewhere `spawn` reports it as unsupported).
    // On macOS and Windows an engine cannot outlive a normal return (the drop guard kills its tree); one left by a
    // killed caller is found by the leftover sweep on the next call.
    #[cfg(target_os = "linux")]
    command.kill_on_parent_exit(true);
    {
        let std_command = command.command_mut();
        std_command.args(args);
        std_command
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }
    let mut guard = match command.spawn() {
        Ok(child) => ChildGuard {
            child,
            ended: false,
        },
        Err(e) => return spawn_failure(format!("could not start {}: {e}", exe.display()), started),
    };

    // Identity first, before anything can wait on or lose the child.
    let recorded = record(&capture_identity(&guard.child));

    let mut stdout_capture = guard
        .child
        .take_stdout()
        .map(|pipe| OutputCapture::capture(pipe, OUTPUT_CAP));
    let mut tail = guard
        .child
        .take_stderr()
        .map(|pipe| StderrTail::plain(pipe, STDERR_TAIL_BYTES));

    let deadline = started + timeout;
    let ended = match (recorded, guard.child.process_handle()) {
        (Err(message), _) => Ended::WaitFailed(format!(
            "the engine's identity could not be recorded, so it was stopped: {message}"
        )),
        (Ok(()), Ok(handle)) => loop {
            if stdout_capture
                .as_ref()
                .is_some_and(|c| c.snapshot().truncated)
            {
                break Ended::OutputCap;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Ended::TimedOut;
            }
            match handle.wait_exited_timeout(left.min(POLL)) {
                Ok(true) => break Ended::Exited,
                Ok(false) => {}
                Err(e) => break Ended::WaitFailed(format!("waiting for the child failed: {e}")),
            }
        },
        (Ok(()), Err(e)) => Ended::WaitFailed(format!("no process handle for the child: {e}")),
    };

    // Every path ends the whole tree: a hung engine, an over-chatty one, and the stragglers of one that exited.
    // The guard records a confirmed reap; one that is not confirmed is tried once more when the guard drops.
    let options = TerminationOptions::default().with_grace(KILL_GRACE);
    let (exit_code, success, reaped) = match guard.terminate(options) {
        Ok(ReapOutcome::Exited(status)) => (status.code(), status.success(), true),
        Ok(ReapOutcome::TimedOut) => (None, false, false),
        // A failed signal must not turn an exited engine into a failure: read its status directly.
        Err(_) => match guard.child.try_wait() {
            Ok(Some(status)) => {
                // The leader is reaped: group signalling is over for this child, a second kill has no target.
                guard.ended = true;
                (status.code(), status.success(), false)
            }
            _ => (None, false, false),
        },
    };

    let stderr_tail = tail
        .as_mut()
        .map(|t| t.finish_within(DRAIN))
        .unwrap_or_default();
    // The bounded drain returns whatever it holds when the budget runs out, so a result is final only when the stream
    // ended cleanly. Order matters (the drain can finish between two reads): wait for the budget, prove
    // `is_finished()` first, and only then read `take_error()` and take the final snapshot with `finish()` (the join).
    // When it is not finished the bytes are a partial snapshot, kept only to report the size, never as the result.
    let (captured, capture_problem) = match stdout_capture.as_mut() {
        Some(c) => {
            let _ = c.finish_within(DRAIN);
            if c.is_finished() {
                let error = c.take_error();
                let out = c.finish();
                let problem = error.map(|e| format!("reading the engine's stdout failed: {e}"));
                (out, problem)
            } else {
                let partial = c.finish_within(Duration::ZERO);
                (
                    partial,
                    Some(
                        "the engine's stdout did not close within the drain budget (a process still holds the pipe)"
                            .to_string(),
                    ),
                )
            }
        }
        None => (Default::default(), None),
    };
    // Output that overflowed between the last poll and the exit is still an over-chatty engine.
    let ended = match ended {
        Ended::Exited if captured.truncated => Ended::OutputCap,
        Ended::Exited => match capture_problem {
            Some(problem) => Ended::WaitFailed(problem),
            None => Ended::Exited,
        },
        other => other,
    };
    Execution {
        ended,
        exit_code,
        success,
        reaped,
        stdout: captured.bytes,
        stderr_tail,
        elapsed_ms: elapsed_ms(started),
    }
}
