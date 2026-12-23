//! Starting the core process as an owned child (`rightkit-child-process`): a
//! kill-on-close job on Windows, a parent-death tie on Unix, a hidden window,
//! and the session secret on stdin (first line, then the handshake line, written by
//! `PrivateChild::spawn_with_extra`). The core exits when stdin reaches
//! end-of-file, so the shell dying (or dropping `CoreProcess`) ends it.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_child_process::{OwnedCommand, StderrTail};
use rightkit_daemon::private::{PrivateChild, PrivateSecret};
use rightkit_daemon::supervisor::SupervisorEvent;
use rightkit_daemon::Suite;
use serde_json::{json, Value};

use crate::host::host;

/// What the shell tells the core on the second stdin line, one JSON object (the first line is
/// the session secret, see `rightkit_daemon::private`). Nothing here is an argument or an
/// environment variable.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Handshake {
    /// The launch's private suite root; the UI service is hosted there.
    pub(crate) suite_root: PathBuf,
    /// The data folder the shell resolved; the core refuses a mismatch.
    pub(crate) data_dir: PathBuf,
    /// Host the agent service. False for the preparing start.
    pub(crate) agent: bool,
    /// Open and upgrade the database only: no sync, outbox, index or agent job.
    pub(crate) prepare: bool,
    /// Hold every outside change in the core too (`outside`).
    pub(crate) hold_outside: bool,
}

/// Most bytes the handshake line may take; it carries six short fields.
const HANDSHAKE_MAX_BYTES: usize = 64 * 1024;

impl Handshake {
    pub(crate) fn to_line(&self) -> String {
        let v = json!({
            "v": 2,
            "suite_root": self.suite_root,
            "data_dir": self.data_dir,
            "agent": self.agent,
            "prepare": self.prepare,
            "hold_outside": self.hold_outside,
        });
        format!("{v}\n")
    }

    /// Read the handshake: one JSON line, through the sidecar's bounded line reader (frame
    /// cap, oversize drain). End of input before a line is an error.
    pub(crate) fn read(reader: &mut impl std::io::BufRead) -> Result<Self, String> {
        let mut buf = Vec::new();
        let v: Value = rightkit_sidecar::read_json_line(reader, &mut buf, HANDSHAKE_MAX_BYTES)
            .map_err(|e| format!("handshake: {e}"))?
            .ok_or_else(|| "no handshake on stdin".to_string())?;
        Self::from_value(&v)
    }

    fn from_value(v: &Value) -> Result<Self, String> {
        if v["v"].as_u64() != Some(2) {
            return Err("handshake: unsupported version".into());
        }
        let text = |key: &str| {
            v[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| format!("handshake: missing {key}"))
        };
        Ok(Self {
            suite_root: text("suite_root")?,
            data_dir: text("data_dir")?,
            agent: v["agent"].as_bool().ok_or("handshake: missing agent")?,
            prepare: v["prepare"].as_bool().ok_or("handshake: missing prepare")?,
            hold_outside: v["hold_outside"]
                .as_bool()
                .ok_or("handshake: missing hold_outside")?,
        })
    }
}

/// the core executable in the folder of this executable. Derived from
/// `current_exe()` only: no path comes from the environment or an argument.
pub(crate) fn core_exe() -> std::io::Result<PathBuf> {
    let me = std::env::current_exe()?;
    let dir = me
        .parent()
        .ok_or_else(|| std::io::Error::other("executable has no folder"))?;
    Ok(dir.join(format!(
        "{}{}",
        host().identity.core_exe_stem,
        std::env::consts::EXE_SUFFIX
    )))
}

/// How much of the core's stderr is kept for the exit log.
const STDERR_TAIL_BYTES: usize = 16 * 1024;

/// A running core. Dropping it closes stdin (a clean exit) and the owned child
/// is reaped by `rightkit-child-process`. The supervisor takes `child` over.
pub(crate) struct CoreProcess {
    pub(crate) child: PrivateChild,
    pub(crate) secret: PrivateSecret,
    /// The core's stderr tail, logged once when the core is seen to have exited.
    stderr: Option<StderrTail>,
    /// Keeps the private suite folder alive; deleted with the last clone.
    pub(crate) suite: Suite,
}

/// Start the core at `exe` with a fresh secret and a fresh private suite.
/// `locked` is the shell's startup verification outcome: a locked core opens
/// nothing. `agent` says whether the core hosts the agent service; `prepare` is [`Handshake`]'s.
pub(crate) fn spawn(
    exe: &Path,
    locked: bool,
    data_dir: &Path,
    agent: bool,
    prepare: bool,
) -> Result<CoreProcess, String> {
    let secret = PrivateSecret::generate().map_err(|e| format!("core secret: {e:?}"))?;
    let suite = Suite::per_run_temp(host().services.ui_service)
        .map_err(|e| format!("private suite: {e}"))?;
    spawn_with(exe, locked, data_dir, agent, prepare, secret, suite)
}

/// Start the core with a secret and suite the shell already holds: a replacement core
/// (`supervise.rs`) takes over the launch's pair, so the shell's endpoint stays valid.
pub(crate) fn spawn_with(
    exe: &Path,
    locked: bool,
    data_dir: &Path,
    agent: bool,
    prepare: bool,
    secret: PrivateSecret,
    suite: Suite,
) -> Result<CoreProcess, String> {
    let handshake = Handshake {
        suite_root: suite.root().to_path_buf(),
        data_dir: data_dir.to_path_buf(),
        agent,
        prepare,
        // Read here so that a replacement core holds what the first one did.
        hold_outside: crate::outside::held(),
    };
    let mut cmd = OwnedCommand::new(exe);
    cmd.command_mut()
        .arg(if locked { "--locked" } else { "--unlocked" })
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd.windows_hide().kill_on_parent_exit(true);
    // Secret line, then the handshake line, both written before this returns.
    let line = handshake.to_line();
    let mut child = PrivateChild::spawn_with_extra(cmd, secret.clone(), Some(line.trim_end()))
        .map_err(|e| format!("start {}: {e}", exe.display()))?;
    let stderr = child.child_mut().take_stderr().map(|pipe| {
        // The tail reaches logs when the core exits: scrub each line as it is captured, so the
        // stored and the printed text never hold an address, token or home-folder name.
        StderrTail::capture(pipe, STDERR_TAIL_BYTES, scrub_stderr_line, |_| {})
    });
    Ok(CoreProcess {
        child,
        secret,
        stderr,
        suite,
    })
}

impl CoreProcess {
    /// How it ended, with the last thing it said, or `None` while it runs (the start-up wait uses this).
    pub(crate) fn exited(&mut self) -> Option<String> {
        match self.child.child_mut().try_wait() {
            Ok(Some(status)) => {
                let said = log_stderr_tail(self.stderr.take(), &status.to_string());
                Some(match said {
                    Some(line) => format!("{status}: {line}"),
                    None => status.to_string(),
                })
            }
            Ok(None) => None,
            Err(e) => Some(format!("status unreadable: {e}")),
        }
    }

    /// Hand the child and its stderr tail to the supervisor.
    pub(crate) fn into_supervised(self) -> (PrivateChild, StderrSlot) {
        (self.child, Arc::new(Mutex::new(self.stderr)))
    }
}

/// One captured stderr line of the core, scrubbed (`rightkit_logs::scrub_text`: e-mail addresses, home-folder names,
/// credentials) before it is stored or printed.
fn scrub_stderr_line(line: &str) -> Option<String> {
    Some(rightkit_logs::scrub_text(line))
}

/// The running core's stderr tail, shared between the launch closure (which stores each new
/// core's) and the event callback (which logs it once that core is seen to have exited).
pub(crate) type StderrSlot = Arc<Mutex<Option<StderrTail>>>;

/// Prints the tail and returns its last line: the core's reason, when it stopped by itself.
fn log_stderr_tail(tail: Option<StderrTail>, status: &str) -> Option<String> {
    let text = tail?.finish_within(Duration::from_secs(1));
    let last = text.lines().rev().find(|line| !line.trim().is_empty())?;
    eprintln!(
        "[{}] core exited ({status}); its stderr tail:
{text}",
        host().identity.log_prefix
    );
    Some(last.trim().to_string())
}

/// The launch closure for `supervise_adopted`: relaunches the core the shell started, beside the
/// same executable, with the launch's own secret and suite. `locked` comes from the supervisor
/// (the lock mirror).
pub(crate) fn launcher(
    exe: PathBuf,
    data_dir: PathBuf,
    agent: bool,
    prepare: bool,
    secret: PrivateSecret,
    suite: Suite,
    slot: StderrSlot,
) -> impl FnMut(bool) -> std::io::Result<PrivateChild> + Send + 'static {
    move |locked| {
        let process = spawn_with(
            &exe,
            locked,
            &data_dir,
            agent,
            prepare,
            secret.clone(),
            suite.clone(),
        )
        .map_err(std::io::Error::other)?;
        let (child, stderr) = (process.child, process.stderr);
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = stderr;
        Ok(child)
    }
}

/// The supervisor's event callback body: log what ended the core (and its stderr tail when it
/// exited by itself). The status the transport reads comes from the supervisor, not from here.
pub(crate) fn log_event(event: &SupervisorEvent, slot: &StderrSlot) {
    match event {
        SupervisorEvent::Exited { code, success, .. } => {
            let tail = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            let why = match code {
                Some(c) => format!("exit code {c}"),
                None => "ended by a signal".to_string(),
            };
            log_core(&format!("ended: {why} (success: {success})"));
            log_stderr_tail(tail, &why);
        }
        SupervisorEvent::Unhealthy { .. } => log_core("ended: stopped answering"),
        SupervisorEvent::StartupTimedOut { .. } => log_core("ended: did not become ready"),
        SupervisorEvent::LaunchFailed { error } => log_core(&format!("did not restart: {error}")),
        SupervisorEvent::Exhausted => log_core("keeps stopping; restarts are over"),
        _ => {}
    }
}

/// One shell log line about the core process.
fn log_core(what: &str) {
    let identity = &host().identity;
    eprintln!(
        "[{}] {} {what}",
        identity.log_prefix, identity.core_exe_stem
    );
}

#[cfg(test)]
mod spawn_tests;
