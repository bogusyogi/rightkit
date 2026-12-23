//! The host launch helpers of rightkit#1849, driven through the public API with real processes.

use rightkit_child_process::{command_terminal, pid_liveness, PidLiveness};
use std::process::Command;

fn shell(script: &str) -> Command {
    let mut command = command_terminal(if cfg!(windows) { "cmd" } else { "sh" });
    command.args([if cfg!(windows) { "/C" } else { "-c" }, script]);
    command
}

#[test]
fn a_terminal_command_runs_and_reports_its_exit_code() {
    let status = shell("exit 3").status().expect("spawn the shell");
    assert_eq!(status.code(), Some(3));
}

#[test]
fn liveness_tells_a_running_pid_from_a_reaped_one() {
    assert_eq!(pid_liveness(std::process::id()), PidLiveness::Alive);
    assert_eq!(pid_liveness(0), PidLiveness::Unknown);

    let mut child = shell("exit 0").spawn().expect("spawn the shell");
    let pid = child.id();
    child.wait().expect("reap the shell");
    assert_eq!(pid_liveness(pid), PidLiveness::Dead);
}

#[cfg(unix)]
#[test]
fn the_jobserver_pair_reaches_only_a_child_that_keeps_it() {
    use rightkit_child_process::{jobserver_descriptors, SanitizeDescriptors};

    let mut pair = [0; 2];
    // SAFETY: `pair` has room for the two descriptors `pipe` writes.
    assert_eq!(unsafe { libc::pipe(pair.as_mut_ptr()) }, 0);
    let [read, write] = pair;
    std::env::set_var(
        "CARGO_MAKEFLAGS",
        format!("--jobserver-auth={read},{write}"),
    );
    assert_eq!(jobserver_descriptors(), vec![read, write]);

    let probe = format!("[ -e /dev/fd/{write} ]");
    assert!(!shell(&probe).status().expect("spawn").success());
    assert!(shell(&probe)
        .keep_jobserver()
        .status()
        .expect("spawn")
        .success());

    // SAFETY: both descriptors were opened above and are closed once.
    unsafe {
        libc::close(read);
        libc::close(write);
    }
}
