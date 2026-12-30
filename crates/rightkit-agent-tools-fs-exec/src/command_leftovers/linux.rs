//! Finding and stopping what a foreground command leaves running, on Linux.
//!
//! A process belongs to a command when it started after it and any of these holds: it carries the
//! mark the command was started with in its environment, it is in the command's session, it holds
//! the writing end of the command's output, or its parent belongs to it. The mark survives `setsid`
//! and a double fork; the output pipe finds a process that cleared its environment. A process that
//! cleared its environment, started its own session, closed the output and lost its parent is not
//! found. The background shells have no mark and never come here.

use super::{Stopped, MARK_ENV};
use std::collections::{BTreeMap, HashSet};
use std::os::fd::AsRawFd;
use std::time::Duration;

/// What a process that is ending by itself gets before it is signalled.
const SETTLE: Duration = Duration::from_millis(150);
/// Between the polite signal and the forced one, and after the forced one.
const SIGNAL_GRACE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(25);

/// One process, by the pair that stays unique when a pid is used again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Identity {
    pid: libc::pid_t,
    started: u64,
}

#[derive(Clone, Debug)]
struct Process {
    id: Identity,
    parent: libc::pid_t,
    session: libc::pid_t,
    name: String,
}

/// Everything about one command that finds what it started.
#[derive(Clone, Debug)]
pub struct Leftovers {
    command: Identity,
    mark: Vec<u8>,
    pipes: Vec<String>,
}

impl Leftovers {
    /// Watch `child`, started with `mark`. Call it before the child is waited on and before its
    /// output is taken. `None` when its process entry cannot be read.
    pub fn watch(child: &tokio::process::Child, mark: &str) -> Option<Self> {
        let pid = libc::pid_t::try_from(child.id()?).ok()?;
        let pipes = [
            child.stdout.as_ref().map(AsRawFd::as_raw_fd),
            child.stderr.as_ref().map(AsRawFd::as_raw_fd),
        ];
        Some(Self {
            command: process(pid)?.id,
            mark: format!("{MARK_ENV}={mark}").into_bytes(),
            pipes: pipes
                .into_iter()
                .flatten()
                .filter_map(|fd| std::fs::read_link(format!("/proc/self/fd/{fd}")).ok())
                .map(|link| link.to_string_lossy().into_owned())
                .filter(|link| link.starts_with("pipe:"))
                .collect(),
        })
    }

    /// The command's processes that are running now, the command itself left out.
    fn find(&self) -> Vec<Process> {
        let own = std::process::id() as libc::pid_t;
        let all = processes();
        // Once nothing is left of the command its pid may lead somebody else's session.
        let session_is_ours = all
            .iter()
            .find(|process| process.id.pid == self.command.pid)
            .is_none_or(|process| process.id == self.command);
        let candidates: Vec<&Process> = all
            .iter()
            .filter(|process| {
                process.id != self.command
                    && process.id.started >= self.command.started
                    && process.id.pid != own
                    && process.id.pid > 1
            })
            .collect();
        let mut found: HashSet<libc::pid_t> = candidates
            .iter()
            .filter(|process| {
                (session_is_ours && process.session == self.command.pid)
                    || self.carries_mark(process.id.pid)
                    || self.writes_output(process.id.pid)
            })
            .map(|process| process.id.pid)
            .collect();
        loop {
            let before = found.len();
            for process in &candidates {
                if found.contains(&process.parent) {
                    found.insert(process.id.pid);
                }
            }
            if found.len() == before {
                break;
            }
        }
        candidates
            .into_iter()
            .filter(|process| found.contains(&process.id.pid))
            .cloned()
            .collect()
    }

    fn carries_mark(&self, pid: libc::pid_t) -> bool {
        std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| {
            environ
                .split(|byte| *byte == 0)
                .any(|entry| entry == self.mark)
        })
    }

    /// Whether `pid` can write to the command's output. The reading end is this process's own.
    fn writes_output(&self, pid: libc::pid_t) -> bool {
        if self.pipes.is_empty() {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            return false;
        };
        entries.flatten().any(|entry| {
            std::fs::read_link(entry.path()).is_ok_and(|link| {
                self.pipes
                    .iter()
                    .any(|pipe| link.as_os_str() == pipe.as_str())
            }) && descriptor_writes(pid, &entry.file_name().to_string_lossy())
        })
    }

    /// Stop everything the command left running: a polite signal, a grace, a forced one. Returns at
    /// once when nothing is left. What is reported gone was seen to be gone.
    pub async fn stop(&self) -> Stopped {
        let mut known: BTreeMap<Identity, String> = BTreeMap::new();
        if self.find().is_empty() {
            return Stopped::default();
        }
        tokio::time::sleep(SETTLE).await;
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            let deadline = tokio::time::Instant::now() + SIGNAL_GRACE;
            loop {
                // A process found once stays a target after its parent is gone.
                let mut fresh = false;
                for process in self.find() {
                    fresh |= known.insert(process.id, process.name).is_none();
                }
                let running: Vec<Identity> = known.keys().copied().filter(is_running).collect();
                if running.is_empty() {
                    break;
                }
                // The forced signal is repeated: a process may start another while it is ended.
                let first = deadline.saturating_duration_since(tokio::time::Instant::now())
                    > SIGNAL_GRACE - POLL;
                if first || fresh || signal == libc::SIGKILL {
                    for target in &running {
                        send(*target, signal);
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(POLL).await;
            }
        }
        let mut stopped = Stopped::default();
        for (id, name) in known {
            let label = format!("{name} (pid {})", id.pid);
            if is_running(&id) {
                stopped.alive.push(label);
            } else {
                stopped.gone.push(label);
            }
        }
        stopped
    }

    /// Force everything the command started to end, without waiting: for a call that was dropped.
    pub fn kill_now(&self) {
        for process in self.find() {
            send(process.id, libc::SIGKILL);
        }
    }
}

fn processes() -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(process)
        .collect()
}

/// A running process; `None` for one that is gone or only waits to be reaped.
fn process(pid: libc::pid_t) -> Option<Process> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (process, state) = parse_stat(pid, &stat)?;
    // The command itself may have exited before it is first looked at; `watch` still needs it.
    (!matches!(state, "Z" | "X") || process.parent == std::process::id() as libc::pid_t)
        .then_some(process)
}

/// `pid (name) state ppid pgrp session .. starttime`; the name may hold spaces and parentheses.
fn parse_stat(pid: libc::pid_t, stat: &str) -> Option<(Process, &str)> {
    let (head, tail) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_string();
    let fields: Vec<&str> = tail.split_whitespace().collect();
    let process = Process {
        id: Identity {
            pid,
            started: fields.get(19)?.parse().ok()?,
        },
        parent: fields.get(1)?.parse().ok()?,
        session: fields.get(3)?.parse().ok()?,
        name,
    };
    Some((process, fields[0]))
}

fn is_running(id: &Identity) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", id.pid)) else {
        return false;
    };
    parse_stat(id.pid, &stat)
        .is_some_and(|(process, state)| process.id == *id && !matches!(state, "Z" | "X"))
}

/// The access mode in `/proc/<pid>/fdinfo/<fd>`: 0 reads, 1 writes, 2 does both.
fn descriptor_writes(pid: libc::pid_t, fd: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")).is_ok_and(|info| {
        info.lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .and_then(|flags| i64::from_str_radix(flags.trim(), 8).ok())
            .is_some_and(|flags| flags & 3 != 0)
    })
}

/// Signal exactly the process `id` names. Its descriptor is opened first and the identity checked
/// after, so a pid that was used again is never signalled.
fn send(id: Identity, signal: libc::c_int) {
    // SAFETY: pidfd_open takes a pid and flags; the result is checked and closed once below.
    let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, id.pid, 0) };
    if descriptor < 0 {
        // No such process, or a kernel without the call.
        if is_running(&id) {
            // SAFETY: `id.pid` is above 1 and names one process.
            unsafe { libc::kill(id.pid, signal) };
        }
        return;
    }
    let descriptor = descriptor as libc::c_int;
    if is_running(&id) {
        // SAFETY: a live descriptor, a signal number, no siginfo and no flags.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                descriptor,
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
    }
    // SAFETY: opened above, closed exactly once.
    unsafe { libc::close(descriptor) };
}

#[cfg(test)]
mod tests {
    use super::super::new_mark;
    use super::*;

    fn started(script: &str, mark: &str) -> tokio::process::Child {
        let mut command = rightkit_child_process::tokio_support::command("/bin/sh");
        command
            .args(["-c", script])
            .env(MARK_ENV, mark)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        rightkit_child_process::tokio_support::lead_session(&mut command);
        command.spawn().expect("sh starts")
    }

    async fn after_exit(script: &str) -> Stopped {
        let mark = new_mark();
        let mut child = started(script, &mark);
        let leftovers = Leftovers::watch(&child, &mark).expect("watched");
        child.wait().await.expect("sh ends");
        // The detached process has to be there before it is looked for.
        tokio::time::sleep(Duration::from_millis(200)).await;
        leftovers.stop().await
    }

    #[tokio::test]
    async fn a_process_in_its_own_session_is_stopped() {
        for script in [
            "setsid sleep 41 &",
            "setsid sh -c 'sleep 42 & sleep 43' > /dev/null 2>&1 &",
            // No mark in its environment: found by the output it holds.
            "env -i setsid sleep 44 &",
        ] {
            let stopped = after_exit(script).await;
            assert!(!stopped.gone.is_empty(), "{script}");
            assert!(stopped.alive.is_empty(), "{script}: {stopped:?}");
        }
    }

    #[tokio::test]
    async fn a_command_that_leaves_nothing_reports_nothing() {
        let stopped = after_exit("true").await;
        assert_eq!(stopped, Stopped::default());
        assert_eq!(stopped.note("host", false), None);
    }

    #[tokio::test]
    async fn another_commands_processes_are_left_alone() {
        let other_mark = new_mark();
        let mut other = started("exec sleep 45", &other_mark);
        let stopped = after_exit("setsid sleep 46 &").await;
        assert_eq!(stopped.gone.len(), 1, "{stopped:?}");
        assert!(other.try_wait().unwrap().is_none(), "still running");
        other.kill().await.unwrap();
    }

    #[test]
    fn a_stat_line_is_read_from_its_last_parenthesis() {
        let stat = "7 (a) b (c)) S 1 7 5 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 987654 0 0";
        let (process, state) = parse_stat(7, stat).unwrap();
        assert_eq!(state, "S");
        assert_eq!(process.name, "a) b (c)");
        assert_eq!((process.parent, process.session), (1, 5));
        assert_eq!(process.id.started, 987654);
        assert!(parse_stat(7, "7 (a) S 1").is_none());
    }
}
