//! Tie a child the caller already spawned to this process (rightkit#1688).

use std::io;

/// Ties the process group of an already-spawned child to this process: when this process dies,
/// even by `SIGKILL`, the child's whole group gets `SIGTERM` and, two seconds later, `SIGKILL`.
/// It arms the same watchdog as [`OwnedCommand::kill_on_parent_exit`](crate::OwnedCommand::kill_on_parent_exit),
/// for a host that builds and spawns its own commands (a `tokio::process::Command` with its own
/// `pre_exec` hooks, say) and cannot go through `OwnedCommand::spawn`.
///
/// The child must lead its own process group (`tokio_support::lead_session`, `setsid`, or
/// `process_group(0)`): the watchdog signals the group named by the child's pid, so a child that
/// shares its parent's group is refused with [`io::ErrorKind::InvalidInput`] rather than left
/// untied. Call it right after the spawn, while the pid is certainly still the child's; the child
/// runs untied until this returns. On failure the child is left running: the caller decides
/// whether to stop it. Costs one helper process, which exits when the child or this process does.
///
/// macOS and Linux only. Every other platform returns [`io::ErrorKind::Unsupported`], never a
/// silent no-op (Windows callers contain the child in a kill-on-close job instead).
pub fn tie_group_to_parent(child_pid: u32) -> io::Result<()> {
    tie_group(child_pid, None)
}

/// [`tie_group_to_parent`] for a child that is most likely done soon: on Linux the helper process is
/// started only if the child still runs after `delay`. Until then nothing is tied but what the caller
/// arranged itself: give the command a parent-death signal (`PR_SET_PDEATHSIG`), which covers the
/// child from its start, though not what the child starts. A child that cannot be tied after `delay`
/// is killed with its group. macOS ties at once, as it has no such signal.
pub fn tie_group_to_parent_after(child_pid: u32, delay: std::time::Duration) -> io::Result<()> {
    tie_group(child_pid, Some(delay))
}

fn tie_group(child_pid: u32, delay: Option<std::time::Duration>) -> io::Result<()> {
    #[cfg(not(target_os = "linux"))]
    let _ = delay;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let pid = libc::pid_t::try_from(child_pid)
            .ok()
            .filter(|pid| *pid > 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "child pid out of range"))?;
        // SAFETY: getpgid only reads the process table.
        let group = unsafe { libc::getpgid(pid) };
        if group < 0 {
            return Err(io::Error::last_os_error());
        }
        if group != pid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the child does not lead its own process group; spawn it with lead_session or process_group(0)",
            ));
        }
        #[cfg(target_os = "linux")]
        if let Some(delay) = delay {
            return crate::process_unix::arm_parent_death_watch_after(child_pid, delay);
        }
        crate::process_unix::arm_parent_death_watch(child_pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = child_pid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tie_group_to_parent needs the macOS or Linux parent-death watchdog",
        ))
    }
}

/// Ties the whole session of an already-spawned terminal leader to this process: when this process
/// dies, every member of the session, whatever its process group, gets `SIGTERM` and, two seconds
/// later, `SIGKILL`. Signals reach only processes proven to be in that session: a process that
/// called `setsid`, or one all of whose recorded relatives died within one 250 ms scan, is not
/// reached. Costs one forked watchdog, which holds no descriptor of this process and exits when
/// the session empties.
///
/// `leader_pid` must be a child that leads its own session (a PTY child does) and is not yet
/// reaped; call it right after the spawn. A live child that leads no session is refused with
/// [`io::ErrorKind::InvalidInput`]; one that already exited succeeds. On failure the child is left
/// running: the caller decides whether to stop it.
///
/// macOS and Linux only; elsewhere [`io::ErrorKind::Unsupported`].
pub fn tie_session_to_parent(leader_pid: u32) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let pid = libc::pid_t::try_from(leader_pid)
            .ok()
            // SAFETY: getpid has no preconditions.
            .filter(|pid| *pid > 1 && *pid != unsafe { libc::getpid() })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "child pid out of range"))?;
        // SAFETY: getsid only reads the process table.
        let session = unsafe { libc::getsid(pid) };
        if session != pid {
            let error = io::Error::last_os_error();
            // macOS answers `ESRCH` for an exited leader, whose jobs may still run: arm, and the
            // watchdog leaves at once if the session is empty.
            if session >= 0 || error.raw_os_error() != Some(libc::ESRCH) {
                if crate::foreign::process_is_zombie(leader_pid) {
                    return Ok(());
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the child does not lead its own session",
                ));
            }
        }
        crate::session_tie::arm_session_watch(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = leader_pid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tie_session_to_parent needs the macOS or Linux parent-death watchdog",
        ))
    }
}
