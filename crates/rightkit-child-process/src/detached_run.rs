//! Running a command outside any job, so what it starts for the user stays running, while the
//! command itself has a deadline, a bounded answer and its tree ended when it overruns.

use crate::{OutputCapture, OwnedChild, OwnedCommand};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A longer or shorter deadline for commands that carry `word` among their arguments, unless they
/// also carry `unless`.
#[derive(Clone, Copy, Debug)]
pub struct ArgLimit {
    pub word: &'static str,
    pub unless: Option<&'static str>,
    pub limit: Duration,
}

/// The first matching entry's limit, else `otherwise`.
pub fn limit_for(args: &[&str], limits: &[ArgLimit], otherwise: Duration) -> Duration {
    limits
        .iter()
        .find(|entry| {
            args.contains(&entry.word) && !entry.unless.is_some_and(|word| args.contains(&word))
        })
        .map_or(otherwise, |entry| entry.limit)
}

/// Whether `command` exited successfully within `limit`. `reap_failed` gets the reason when an
/// overrunning tree could not be ended within `reap`.
pub fn status_detached_within(
    command: Command,
    limit: Duration,
    reap: Duration,
    reap_failed: impl FnOnce(String),
) -> bool {
    OwnedCommand::from_command(command)
        .spawn_uncontained_detached()
        .is_ok_and(|child| finish(child, limit, reap, reap_failed))
}

/// How long the rest of an exited command's output may take to arrive.
const OUTPUT_TAIL: Duration = Duration::from_secs(1);

/// The first `max_bytes` bytes `command` printed, when it exited successfully within `limit`.
/// Something it left running may keep the pipe open: that never holds up the caller, who gets what
/// was printed until then.
pub fn output_detached_within(
    mut command: Command,
    limit: Duration,
    reap: Duration,
    max_bytes: usize,
    reap_failed: impl FnOnce(String),
) -> Option<Vec<u8>> {
    command.stdout(Stdio::piped());
    let mut child = OwnedCommand::from_command(command)
        .spawn_uncontained_detached()
        .ok()?;
    let pipe = child.take_stdout()?;
    let mut output = OutputCapture::try_capture(pipe, max_bytes).ok()?;
    if !finish(child, limit, reap, reap_failed) {
        return None;
    }
    let captured = output.finish_within(OUTPUT_TAIL);
    output.take_error().is_none().then_some(captured.bytes)
}

fn finish(
    mut child: OwnedChild,
    limit: Duration,
    reap: Duration,
    reap_failed: impl FnOnce(String),
) -> bool {
    match child.wait_timeout(limit) {
        Ok(Some(status)) => status.success(),
        _ => {
            if let Err(error) = child.terminate_tree_bounded(reap) {
                reap_failed(error.to_string());
            }
            false
        }
    }
}
