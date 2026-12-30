//! Whether a folder watch says it is live.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rightkit_disk_cleanup::live_refresh::{Host, LiveRefresh};

#[test]
fn nothing_is_live_before_a_watch_runs() {
    assert!(!LiveRefresh::new().live());
}

struct Quiet(PathBuf);

impl Host for Quiet {
    fn own_state(&self) -> PathBuf {
        self.0.clone()
    }
    fn log(&self, _line: &str) {}
    fn stale(&mut self) {}
    fn apply(&mut self, _changes: Vec<PathBuf>, _lost: bool) {}
    fn save_if_due(&mut self) {}
}

#[test]
fn a_stopped_watch_is_not_live() {
    static WATCH: LiveRefresh = LiveRefresh::new();
    let root = std::env::temp_dir().join(format!("rightkit-live-{}", std::process::id()));
    std::fs::create_dir_all(root.join("followed")).unwrap();
    let host = Quiet(root.join("state"));
    WATCH.start("live-test", host, root.join("followed"), 0, |line| {
        panic!("{line}")
    });
    let started = Instant::now();
    while !WATCH.live() && started.elapsed() < Duration::from_secs(10) {
        rightkit_wait::named("live test start").settle(Duration::from_millis(20));
    }
    assert!(WATCH.live());
    WATCH.stop();
    assert!(!WATCH.live());
    std::fs::remove_dir_all(root).unwrap();
}
