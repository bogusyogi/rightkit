#![cfg(unix)]

use super::{AdoptedIdentity, SignalResult};
use std::{
    num::NonZeroU32,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

fn state(pid: u32) -> String {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn wait_for(pid: u32, stopped: bool) -> bool {
    for _ in 0..100 {
        if state(pid).starts_with('T') == stopped {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn suspend_then_resume_stops_and_continues_the_identified_process() {
    let mut child = Command::new("sleep")
        .arg("30")
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn sleep");
    let pid = NonZeroU32::new(child.id()).unwrap();
    let identity = AdoptedIdentity::capture(pid)
        .expect("capture")
        .expect("identity");
    assert_eq!(identity.suspend().unwrap(), SignalResult::Delivered);
    assert!(wait_for(pid.get(), true), "process did not stop");
    assert_eq!(identity.resume().unwrap(), SignalResult::Delivered);
    assert!(wait_for(pid.get(), false), "process did not continue");
    child.kill().expect("kill");
    let _ = child.wait();
    assert_eq!(identity.suspend().unwrap(), SignalResult::Gone);
}

#[test]
fn suspend_and_resume_refuse_this_process() {
    let pid = NonZeroU32::new(std::process::id()).unwrap();
    let identity = AdoptedIdentity::capture(pid)
        .expect("capture")
        .expect("identity");
    assert_eq!(
        identity.suspend().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        identity.resume().unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
}
