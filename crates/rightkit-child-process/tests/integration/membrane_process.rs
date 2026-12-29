#![cfg(unix)]

use rightkit_child_process::{
    OwnedChild, OwnedCommand, ReapOutcome, TerminationOptions, UnixContainment,
};
use std::{
    io::{BufRead, BufReader, Read},
    process::{ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};

fn helper(unix_script: &str) -> OwnedCommand {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", unix_script]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    OwnedCommand::from_command(command)
}

fn sleeper() -> OwnedCommand {
    helper("trap '' TERM; printf 'READY\\n'; exec sleep 2")
}

fn read_ready(child: &mut OwnedChild) -> BufReader<ChildStdout> {
    let mut stdout = BufReader::new(child.take_stdout().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "READY");
    stdout
}

#[test]
fn std_child_borrow_and_independent_exit_reader_share_status() {
    let mut child = sleeper().spawn().unwrap();
    {
        let mut native = child.child();
        assert!(native.stdin.as_mut().is_some());
        assert!(native.stdout.as_ref().is_some());
        assert!(native.stderr.as_ref().is_some());
        assert!(native.try_wait().unwrap().is_none());
    }
    let _stdout = read_ready(&mut child);
    assert!(child.take_stdin().is_some());
    assert!(child.take_stderr().is_some());
    let reader = child.process_handle().unwrap();
    let copy = reader.try_clone().unwrap();
    assert_eq!(copy.creation_time(), reader.creation_time());
    let waiter = thread::spawn(move || copy.wait().unwrap());
    let status = child.terminate_tree().unwrap();
    assert_eq!(waiter.join().unwrap(), status);
    assert_eq!(reader.try_wait().unwrap(), Some(status));
    assert_eq!(child.child().wait().unwrap(), status);
}

#[test]
fn creation_timestamp_is_present_on_native_hosts() {
    let mut child = sleeper().spawn().unwrap();
    let _stdout = read_ready(&mut child);
    let created = child.creation_time().expect("native creation timestamp");
    assert!(created <= SystemTime::now());
    assert!(created > SystemTime::UNIX_EPOCH);
    let reader = child.process_handle().unwrap();
    assert_eq!(reader.creation_time(), Some(created));
}

#[test]
fn term_then_kill_escalates_at_configured_grace() {
    use std::os::unix::process::ExitStatusExt;
    let mut command = sleeper();
    command.unix_containment(UnixContainment::Session);
    let mut child = command.spawn().unwrap();
    let _stdout = read_ready(&mut child);
    let grace = Duration::from_millis(100);
    let started = Instant::now();
    let status = child
        .terminate_tree_with_options(TerminationOptions::default().with_grace(grace))
        .unwrap();
    assert!(started.elapsed() < grace + Duration::from_secs(1));
    assert!(started.elapsed() >= grace);
    assert_eq!(status.signal(), Some(libc::SIGKILL));
}

#[test]
fn zero_grace_supports_immediate_escalation_and_bounded_reap() {
    let mut child = sleeper().spawn().unwrap();
    let _stdout = read_ready(&mut child);
    let started = Instant::now();
    assert!(matches!(
        child
            .terminate_tree_bounded_with_options(
                Duration::from_secs(1),
                TerminationOptions::default(),
            )
            .unwrap(),
        ReapOutcome::Exited(_)
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn detached_child_survives_owner_drop_and_exit_reader_remains_usable() {
    let mut child = sleeper().spawn_uncontained_detached().unwrap();
    let stdout = read_ready(&mut child);
    let reader = child.process_handle().unwrap();
    drop(child);
    thread::sleep(Duration::from_millis(50));
    assert!(reader.try_wait().unwrap().is_none());
    assert!(reader
        .wait_timeout(Duration::from_secs(5))
        .unwrap()
        .is_some());
    drop(stdout);
}

#[test]
fn session_mode_creates_session_and_group_led_by_child() {
    let mut command = sleeper();
    command.unix_containment(UnixContainment::Session);
    let mut child = command.spawn().unwrap();
    let _stdout = read_ready(&mut child);
    assert_eq!(
        unsafe { libc::getsid(child.id() as i32) },
        child.id() as i32
    );
    assert_eq!(
        unsafe { libc::getpgid(child.id() as i32) },
        child.id() as i32
    );
}

#[test]
fn tree_termination_reaches_descendant_while_the_exited_parent_is_unreaped() {
    let mut child = helper("sleep 2 & printf 'READY\\n'; exit 0")
        .spawn()
        .unwrap();
    let mut stdout = read_ready(&mut child);
    // The parent exits on its own and is deliberately not reaped: the unreaped zombie still
    // pins the group id, which is what makes the group signal below safe. (After a reap,
    // group signalling is over; tests/tree_identity.rs covers that.)
    thread::sleep(Duration::from_millis(200));
    // Descendant inherited stdout; EOF proves its retained group was killed.
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.read_to_end(&mut bytes);
        let _ = sender.send(result);
    });
    assert!(receiver.recv_timeout(Duration::from_millis(20)).is_err());
    child
        .terminate_tree_with_options(TerminationOptions::default())
        .unwrap();
    receiver
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap();
    reader.join().unwrap();
}
