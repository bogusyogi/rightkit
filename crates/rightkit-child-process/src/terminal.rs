use std::{
    io,
    process::{Command, ExitStatus},
};

/// A `std::process::Command` for a child that writes to the user's terminal (rightkit#1849).
///
/// Unlike [`command_std`](crate::command_std) it sets no Windows creation flag, so a console
/// child stays attached to this process's console. On Unix the child keeps descriptors 0, 1 and
/// 2 as the command wires them (inherited by default for `spawn` and `status`) and no other: add
/// more with `SanitizeDescriptors::sanitize_descriptors(&[fd])`, or the jobserver pair with
/// `keep_jobserver`. [`status_inherited_terminal`] sweeps again and drops those additions, so
/// run such a command with its own `spawn` or `status`. The async variant is
/// `tokio_support::command_terminal` (feature `tokio`).
pub fn command_terminal(program: impl AsRef<std::ffi::OsStr>) -> Command {
    // windowless: not applied on purpose, this child writes to the caller's console
    let command = Command::new(program);
    #[cfg(unix)]
    let command = {
        let mut command = command;
        crate::SanitizeDescriptors::sanitize_descriptors(&mut command, &[]);
        command
    };
    command
}

/// Run a foreground terminal pass-through & wait without an execution deadline.
///
/// Preserves arguments, environment, working directory & stdio. Unconfigured stdio inherits
/// the parent's streams, as for `Command::status`. On Unix, descriptors above stderr are
/// marked close-on-exec, including descriptors allowed by an earlier sanitizing hook.
/// No process group, session, console-window flag, containment job or capture is installed.
/// In particular, Unix children stay in the caller's foreground process group unless the
/// caller itself configured otherwise. This is an intentionally uncontained terminal operation,
/// distinct from [`crate::OwnedCommand`]; it does not change owned-child defaults.
/// Returns the original standard-library launch/wait result, without runner provenance.
pub fn status_inherited_terminal(command: &mut Command) -> io::Result<ExitStatus> {
    #[cfg(unix)]
    crate::SanitizeDescriptors::sanitize_descriptors(command, &[]);
    command.status()
}
