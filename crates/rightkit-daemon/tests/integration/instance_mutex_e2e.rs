//! One running copy per user, on a real mutex under a name only this test process uses.
#![cfg(windows)]

use rightkit_daemon::instance_mutex::{InstanceError, InstanceLock};

fn quiet(_: &str, _: &windows::core::Error, _: &str) {}

fn name(sid: &str) -> String {
    format!("Local\\rightkit-instance-test-{}-{sid}", std::process::id())
}

#[test]
fn live_second_acquire_reports_already_running() {
    let first = InstanceLock::acquire(name, quiet);
    assert!(first.is_ok(), "the first acquire takes the mutex");
    assert!(matches!(
        InstanceLock::acquire(name, quiet),
        Err(InstanceError::AlreadyRunning)
    ));
}
