//! End to end over the real OS transport (bogusyogi/rightkit#867): a post wakes a watcher of
//! that name, and a lease reads live while it is held.

#![cfg(any(windows, target_os = "macos"))]

use rightkit_signal::{post, Lease, LeaseMonitor, Watcher};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(10);

#[test]
fn a_post_wakes_the_watcher_of_that_name() {
    let id = std::process::id();
    let other = format!("dev.rightkit.test.{id}.other");
    let wanted = format!("dev.rightkit.test.{id}.wanted");
    let (tx, rx) = mpsc::channel();
    let _watcher = Watcher::start(&[&other, &wanted], move |index, name| {
        let _ = tx.send((index, name.to_owned()));
    })
    .expect("watch");
    post(&wanted).expect("post");
    assert_eq!(rx.recv_timeout(LIMIT).expect("woken"), (1, wanted));
}

#[test]
fn a_held_lease_reads_live() {
    let name = format!("dev.rightkit.test.{}.lease", std::process::id());
    let monitor = LeaseMonitor::start(&name).expect("monitor");
    assert!(monitor.last_seen().is_none());
    let _lease = Lease::start(&name, Duration::from_millis(50), || true).expect("lease");
    let deadline = Instant::now() + LIMIT;
    while !monitor.is_live(LIMIT) {
        assert!(Instant::now() < deadline, "the lease never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
}
