//! End to end (macOS): a member of a tied group that ignores `SIGTERM` is killed even though the
//! group leader leaves at once. The leader and the member are this test's own children, so it
//! reaps both; the supervisor is this test binary run again (`RK_STUBBORN_ROLE`), which ties the
//! leader's group and is then SIGKILLed. The control: a leader that leaves on its own while the
//! supervisor lives keeps its members running, and the watchdog ends when the group is empty.
//!
//! Three orders are driven: the supervisor first; the leader first with the supervisor just after
//! it; and both gone before the watchdog, held by `SIGSTOP`, runs again. Not covered: a leader
//! already gone when the watchdog registers it.
#![cfg(target_os = "macos")]

use std::io::{BufRead, BufReader};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ROLE: &str = "RK_STUBBORN_ROLE";

/// Kills and reaps a child of this test, on every way out.
struct Owned(Child);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Reads `source` until a line ends with `wanted`, then keeps draining it.
fn wait_for_line(source: impl std::io::Read + Send + 'static, wanted: &'static str) {
    let (report, reported) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(source).lines().map_while(Result::ok) {
            if line.ends_with(wanted) {
                let _ = report.send(());
            }
        }
    });
    reported
        .recv_timeout(Duration::from_secs(20))
        .expect("the process reports that it is ready");
}

/// Starts this binary again as the supervisor of `leader`'s group, running `test`; returns it
/// once the group is tied. `marker` is an extra filter that matches no test, there to be found in
/// the process table: the watchdog is a fork of the supervisor and has the same command line.
fn start_supervisor(test: &str, leader: u32, marker: &str) -> Owned {
    let mut supervisor = Owned(
        Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", test, marker, "--nocapture"])
            .env(ROLE, leader.to_string())
            .stdout(Stdio::piped())
            .spawn()
            .expect("supervisor starts"),
    );
    wait_for_line(supervisor.0.stdout.take().expect("stdout"), "tied");
    supervisor
}

/// The supervisor's side of a test: ties the group named in `ROLE` and waits to be killed.
fn ran_as_supervisor() -> bool {
    let Ok(leader) = std::env::var(ROLE) else {
        return false;
    };
    rightkit_child_process::tie_group_to_parent(leader.parse().expect("leader pid")).expect("tie");
    println!("tied");
    std::thread::sleep(Duration::from_secs(600));
    true
}

/// The processes other than `supervisor` that carry `marker`: its watchdogs.
fn watchdogs(marker: &str, supervisor: u32) -> Vec<u32> {
    let listed = Command::new("ps")
        .args(["-axww", "-o", "pid=,command="])
        .output()
        .expect("ps runs");
    assert!(listed.status.success(), "ps lists processes");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter(|line| line.contains(marker))
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
        .filter(|pid| *pid != supervisor)
        .collect()
}

#[test]
fn a_leader_that_left_on_its_own_leaves_its_members_running() {
    if ran_as_supervisor() {
        return;
    }

    let mut leader = Owned(
        Command::new("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .expect("leader starts"),
    );
    let group = i32::try_from(leader.0.id()).expect("pid");
    let mut member = Owned(
        Command::new("sleep")
            .arg("300")
            .process_group(group)
            .spawn()
            .expect("member starts"),
    );
    let marker = format!("rk-watchdog-{}-{group}", std::process::id());
    let supervisor = start_supervisor(
        "a_leader_that_left_on_its_own_leaves_its_members_running",
        leader.0.id(),
        &marker,
    );
    let supervisor_pid = supervisor.0.id();
    assert_eq!(
        watchdogs(&marker, supervisor_pid).len(),
        1,
        "one watchdog armed"
    );

    leader.0.kill().expect("end the leader");
    leader.0.wait().expect("reap the leader");
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        member.0.try_wait().expect("member status").is_none(),
        "the member was signalled although the supervisor lives"
    );
    assert_eq!(
        watchdogs(&marker, supervisor_pid).len(),
        1,
        "the watchdog stays while the group holds a process"
    );

    member.0.kill().expect("end the member");
    member.0.wait().expect("reap the member");
    let emptied = Instant::now();
    while !watchdogs(&marker, supervisor_pid).is_empty() {
        assert!(
            emptied.elapsed() < Duration::from_secs(10),
            "the watchdog stayed after its group was empty"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The leader leaves, and the supervisor dies long afterwards: the member still goes.
#[test]
fn a_member_is_killed_when_the_supervisor_dies_long_after_the_leader() {
    if ran_as_supervisor() {
        return;
    }

    let mut leader = Owned(
        Command::new("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .expect("leader starts"),
    );
    let group = i32::try_from(leader.0.id()).expect("pid");
    let mut member = Owned(
        Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 300"])
            .process_group(group)
            .stdout(Stdio::piped())
            .spawn()
            .expect("member starts"),
    );
    wait_for_line(member.0.stdout.take().expect("stdout"), "ready");
    let mut supervisor = start_supervisor(
        "a_member_is_killed_when_the_supervisor_dies_long_after_the_leader",
        leader.0.id(),
        "rk-unused",
    );

    leader.0.kill().expect("end the leader");
    leader.0.wait().expect("reap the leader");
    std::thread::sleep(Duration::from_secs(1));
    supervisor.0.kill().expect("SIGKILL the supervisor");
    supervisor.0.wait().expect("reap the supervisor");

    let killed = Instant::now();
    let mut status = None;
    while status.is_none() && killed.elapsed() < Duration::from_secs(10) {
        status = member.0.try_wait().expect("member status");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        status.and_then(|status| status.signal()),
        Some(libc::SIGKILL),
        "the member that ignores SIGTERM is killed"
    );
}

/// The leader's exit is reported first and the supervisor dies inside the watchdog's 200 ms
/// window: the member still goes.
#[test]
fn a_member_is_killed_when_the_leader_leaves_just_before_the_supervisor() {
    if ran_as_supervisor() {
        return;
    }

    // An attempt counts only when the supervisor was dead well inside the window: a busy machine
    // can stretch the pause, and then the watchdog rightly sees a leader that left on its own.
    for _ in 0..20 {
        let mut leader = Owned(
            Command::new("sleep")
                .arg("300")
                .process_group(0)
                .spawn()
                .expect("leader starts"),
        );
        let group = i32::try_from(leader.0.id()).expect("pid");
        let mut member = Owned(
            Command::new("sh")
                .args(["-c", "trap '' TERM; echo ready; exec sleep 300"])
                .process_group(group)
                .stdout(Stdio::piped())
                .spawn()
                .expect("member starts"),
        );
        wait_for_line(member.0.stdout.take().expect("stdout"), "ready");
        let mut supervisor = start_supervisor(
            "a_member_is_killed_when_the_leader_leaves_just_before_the_supervisor",
            leader.0.id(),
            "rk-unused",
        );

        let left = Instant::now();
        leader.0.kill().expect("end the leader");
        leader.0.wait().expect("reap the leader");
        // Long enough for the watchdog to be told about the leader alone.
        std::thread::sleep(Duration::from_millis(20));
        supervisor.0.kill().expect("SIGKILL the supervisor");
        supervisor.0.wait().expect("reap the supervisor");
        if left.elapsed() > Duration::from_millis(100) {
            continue;
        }

        let killed = Instant::now();
        let mut status = None;
        while status.is_none() && killed.elapsed() < Duration::from_secs(10) {
            status = member.0.try_wait().expect("member status");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(
            status.and_then(|status| status.signal()),
            Some(libc::SIGKILL),
            "the member that ignores SIGTERM is killed"
        );
        return;
    }
    panic!("the supervisor never died within 100 ms of the leader: the machine is too busy");
}

/// A watchdog held by `SIGSTOP`; it runs again when this is dropped.
struct Held(String);

impl Held {
    fn hold(watchdog: u32) -> Self {
        let held = Self(watchdog.to_string());
        held.signal("-STOP");
        held
    }

    fn signal(&self, signal: &str) {
        let sent = Command::new("kill").args([signal, &self.0]).status();
        assert!(sent.is_ok_and(|status| status.success()), "kill {signal}");
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = Command::new("kill").args(["-CONT", &self.0]).status();
    }
}

/// The leader and the supervisor are both gone before the watchdog runs again: the member goes.
#[test]
fn a_member_is_killed_when_both_exits_wait_for_the_watchdog() {
    if ran_as_supervisor() {
        return;
    }

    let mut leader = Owned(
        Command::new("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .expect("leader starts"),
    );
    let group = i32::try_from(leader.0.id()).expect("pid");
    let mut member = Owned(
        Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 300"])
            .process_group(group)
            .stdout(Stdio::piped())
            .spawn()
            .expect("member starts"),
    );
    wait_for_line(member.0.stdout.take().expect("stdout"), "ready");
    let marker = format!("rk-watchdog-{}-{group}", std::process::id());
    let mut supervisor = start_supervisor(
        "a_member_is_killed_when_both_exits_wait_for_the_watchdog",
        leader.0.id(),
        &marker,
    );
    let armed = watchdogs(&marker, supervisor.0.id());
    assert_eq!(armed.len(), 1, "one watchdog armed");

    let held = Held::hold(armed[0]);
    leader.0.kill().expect("end the leader");
    leader.0.wait().expect("reap the leader");
    supervisor.0.kill().expect("SIGKILL the supervisor");
    supervisor.0.wait().expect("reap the supervisor");
    drop(held);

    let killed = Instant::now();
    let mut status = None;
    while status.is_none() && killed.elapsed() < Duration::from_secs(10) {
        status = member.0.try_wait().expect("member status");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        status.and_then(|status| status.signal()),
        Some(libc::SIGKILL),
        "the member that ignores SIGTERM is killed"
    );
}

#[test]
fn a_member_that_ignores_sigterm_is_killed_after_the_leader_left() {
    if ran_as_supervisor() {
        return;
    }

    let mut leader = Owned(
        Command::new("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .expect("leader starts"),
    );
    let group = i32::try_from(leader.0.id()).expect("pid");
    let mut member = Owned(
        Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; exec sleep 300"])
            .process_group(group)
            .stdout(Stdio::piped())
            .spawn()
            .expect("member starts"),
    );
    wait_for_line(member.0.stdout.take().expect("stdout"), "ready");

    let mut supervisor = start_supervisor(
        "a_member_that_ignores_sigterm_is_killed_after_the_leader_left",
        leader.0.id(),
        "rk-unused",
    );
    supervisor.0.kill().expect("SIGKILL the supervisor");
    supervisor.0.wait().expect("reap the supervisor");

    let killed = Instant::now();
    let (mut leader_status, mut member_status) = (None, None);
    while (leader_status.is_none() || member_status.is_none())
        && killed.elapsed() < Duration::from_secs(10)
    {
        if leader_status.is_none() {
            leader_status = leader.0.try_wait().expect("leader status");
        }
        if member_status.is_none() {
            member_status = member.0.try_wait().expect("member status");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        leader_status.and_then(|status| status.signal()),
        Some(libc::SIGTERM),
        "the leader leaves on SIGTERM"
    );
    assert_eq!(
        member_status.and_then(|status| status.signal()),
        Some(libc::SIGKILL),
        "the member that ignores SIGTERM is killed"
    );
}
