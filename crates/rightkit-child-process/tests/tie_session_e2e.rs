//! End to end: `tie_session_to_parent` (CodeRight #448). The supervisor is this test binary run
//! again (`RK_SESSION_ROLE`): it starts a session leader, ties it (or not) and waits.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::io::{BufRead, BufReader};
use std::os::fd::{IntoRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ROLE: &str = "RK_SESSION_ROLE";
const PIDS: &str = "RK_SESSION_PIDS";

fn leading_a_session(command: &mut Command) -> &mut Command {
    command.stdin(Stdio::null()).stdout(Stdio::null());
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

/// `(pid, process group, arguments)` of every process.
fn processes() -> Vec<(u32, u32, String)> {
    let output = Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=,pgid=,args="])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let group = fields.next()?.parse().ok()?;
            Some((pid, group, fields.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

/// `(pid, process group)` of those sleeps recorded in `pids` that still run. The arguments are read
/// again, so a number that now belongs to another program is not one of them.
fn jobs(pids: &Path) -> Vec<(u32, u32)> {
    let recorded = std::fs::read_to_string(pids).unwrap_or_default();
    let recorded: Vec<u32> = recorded
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n')?.parse().ok())
        .collect();
    processes()
        .into_iter()
        .filter(|(pid, _, args)| recorded.contains(pid) && args == "sleep 300")
        .map(|(pid, group, _)| (pid, group))
        .collect()
}

#[test]
fn supervisor_role() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let pids = std::env::var_os(PIDS).expect("pid file");
    let mut leader = if role == "ends" {
        let mut command = Command::new("sleep");
        command.arg("1");
        command
    } else {
        // `set -m` gives each job a process group of its own, as an interactive shell does.
        let mut command = Command::new("bash");
        command.args([
            "-c",
            "set -m; sleep 300 & echo $! >> \"$0\"; sleep 300 & echo $! >> \"$0\"; wait",
        ]);
        command.arg(pids);
        command
    };
    let mut child = leading_a_session(&mut leader)
        .spawn()
        .expect("leader starts");
    if role != "untied" {
        rightkit_child_process::tie_session_to_parent(child.id()).expect("tie");
    }
    println!("leader {}", child.id());
    let _ = child.wait();
    std::thread::sleep(Duration::from_secs(600));
}

/// Starts the supervisor and returns it once it has reported its leader. `marker` appears in its
/// arguments, which its forked watchdog shares.
fn supervisor(role: &str, pids: &Path, marker: &str) -> Child {
    let mut supervisor = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "supervisor_role",
            "--nocapture",
            "--skip",
            marker,
        ])
        .env(ROLE, role)
        .env(PIDS, pids)
        .stdout(Stdio::piped())
        .spawn()
        .expect("supervisor starts");
    let (report, reported) = std::sync::mpsc::channel();
    let stdout = supervisor.stdout.take().expect("stdout");
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("leader ") {
                let _ = report.send(line);
            }
        }
    });
    reported
        .recv_timeout(Duration::from_secs(20))
        .expect("the supervisor reports its leader");
    supervisor
}

fn within(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

fn survivors_after_kill(role: &str) -> usize {
    let dir = tempfile::tempdir().expect("scratch folder");
    let pids = dir.path().join("pids");
    let mut supervisor = supervisor(role, &pids, "rk-session-jobs");
    assert!(
        within(Duration::from_secs(10), || jobs(&pids).len() == 2),
        "both jobs run"
    );
    let running = jobs(&pids);
    assert_ne!(running[0].1, running[1].1, "each job has its own group");
    // Let the watchdog record the jobs.
    std::thread::sleep(Duration::from_millis(800));
    supervisor.kill().expect("SIGKILL the supervisor");
    supervisor.wait().expect("reap");
    within(Duration::from_secs(3), || jobs(&pids).is_empty());
    let survivors = jobs(&pids);
    for &(pid, _) in &survivors {
        // SAFETY: a sleep this test started, seen running just above.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
    survivors.len()
}

#[test]
fn a_killed_supervisor_takes_every_job_of_its_terminal_session() {
    assert_eq!(survivors_after_kill("untied"), 2);
    assert_eq!(survivors_after_kill("tied"), 0);
}

/// Whether the read end reports that nobody holds the other end any more.
fn hung_up(fd: RawFd) -> bool {
    let mut byte = 0u8;
    // SAFETY: reading one byte into a local from a non-blocking descriptor.
    let read = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
    read == 0 || (read < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EIO))
}

#[test]
fn the_session_watchdog_holds_no_terminal_or_pipe_open() {
    // Every end is opened close-on-exec in one step: a sibling test forks children while this one runs, and a child that
    // inherited an end would keep it from hanging up.
    let terminal_end = |path: &str| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(path)
            .expect("terminal end")
            .into_raw_fd()
    };
    let master = terminal_end("/dev/ptmx");
    // SAFETY: a pty master just opened; the name is copied before anything else can ask for one.
    let name = unsafe {
        assert_eq!(libc::grantpt(master), 0);
        assert_eq!(libc::unlockpt(master), 0);
        std::ffi::CStr::from_ptr(libc::ptsname(master))
            .to_str()
            .expect("terminal name")
            .to_owned()
    };
    let slave = terminal_end(&name);
    let (reader, writer) = std::io::pipe().expect("pipe");
    let pipe = [reader.into_raw_fd(), writer.into_raw_fd()];
    // SAFETY: descriptors just opened.
    unsafe {
        for fd in [master, pipe[0]] {
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        }
    }
    let mut command = Command::new("sleep");
    command.arg("30");
    let mut leader = leading_a_session(&mut command).spawn().expect("leader");
    rightkit_child_process::tie_session_to_parent(leader.id()).expect("tie");
    // SAFETY: closing this test's own ends.
    unsafe {
        libc::close(slave);
        libc::close(pipe[1]);
    }
    let terminal = within(Duration::from_secs(2), || hung_up(master));
    let piped = within(Duration::from_secs(2), || hung_up(pipe[0]));
    let _ = leader.kill();
    let _ = leader.wait();
    // SAFETY: as above.
    unsafe {
        libc::close(master);
        libc::close(pipe[0]);
    }
    assert!(terminal, "the watchdog holds the terminal open");
    assert!(piped, "the watchdog holds the pipe open");
}

#[test]
fn the_session_watchdog_exits_after_its_terminal_ends_normally() {
    let marker = format!("rk-session-ends-{}", std::process::id());
    let marked = || {
        processes()
            .iter()
            .filter(|(_, _, args)| args.contains(&marker))
            .count()
    };
    let mut supervisor = supervisor("ends", Path::new(""), &marker);
    assert_eq!(marked(), 2, "the supervisor and its watchdog");
    let left = within(Duration::from_secs(5), || marked() == 1);
    let _ = supervisor.kill();
    let _ = supervisor.wait();
    assert!(left, "the watchdog outlived its session");
}

#[test]
fn a_child_that_leads_no_session_is_refused() {
    let mut child = Command::new("sleep").arg("30").spawn().expect("spawn");
    let refused = rightkit_child_process::tie_session_to_parent(child.id());
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(
        refused.expect_err("refused").kind(),
        std::io::ErrorKind::InvalidInput
    );
}
