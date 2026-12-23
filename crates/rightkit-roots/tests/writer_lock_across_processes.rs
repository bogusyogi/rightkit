//! Two processes that open the same suite agree on one app root, and the writer lock of that root
//! is held by exactly one of them. A holder that dies releases the lock. The second process is a
//! real child of this test binary, started with the same test filter, never a mock.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rightkit_roots::{AppRoot, AppRootError, Suite};

const APP: &str = "ledger-notes";
const CHILD_SUITE_ENV: &str = "RK_ROOTS_TEST_CHILD_SUITE";
const CHILD_TEST: &str = "child_process_takes_the_writer_lock_of_the_shared_root";

/// Kills and reaps the child when dropped, so a failing assertion never leaves it running.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs only when started as the child by the parent test below; a normal run returns at once.
#[test]
fn child_process_takes_the_writer_lock_of_the_shared_root() {
    let Some(suite_root) = std::env::var_os(CHILD_SUITE_ENV) else {
        return;
    };
    let suite = Suite::at(PathBuf::from(suite_root)).expect("the parent passes an absolute root");
    let root = AppRoot::new(&suite, APP).expect("the child opens the app root");
    let _lock = root
        .lock_writer()
        .expect("the child takes the free writer lock");
    // On a line of its own: libtest prints `test NAME ... ` without ending the line.
    println!("\nLOCKED {}", root.root().display());
    // Held until the parent kills this process.
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn two_processes_resolve_the_same_app_root_and_only_one_holds_its_writer_lock() {
    let suite = Suite::per_run_temp("writer-lock").expect("a private scratch suite");

    let child = Command::new(std::env::current_exe().expect("the test binary path"))
        .args([CHILD_TEST, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_SUITE_ENV, suite.root())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the child process starts");
    let mut child = ChildGuard(child);

    let mut stdout = BufReader::new(child.0.stdout.take().expect("piped stdout"));
    let child_root = loop {
        let mut line = String::new();
        let read = stdout
            .read_line(&mut line)
            .expect("read the child's output");
        assert!(read > 0, "the child exited before it took the lock");
        if let Some(path) = line.trim_end().strip_prefix("LOCKED ") {
            break path.to_string();
        }
    };

    let root = AppRoot::new(&suite, APP).expect("the parent opens the same app root");
    assert_eq!(
        child_root,
        root.root().display().to_string(),
        "both processes must resolve the same app root"
    );

    match root.lock_writer() {
        Err(AppRootError::WriterBusy(_)) => {}
        Err(other) => panic!("expected the lock to be busy, got: {other}"),
        Ok(_) => panic!("a second writer must not get the lock while the child holds it"),
    }
    assert!(
        matches!(
            root.lock_writer_within(Duration::from_millis(200)),
            Err(AppRootError::WriterBusy(_))
        ),
        "waiting briefly does not get past a live holder"
    );

    // The holder dies: the OS releases its lock, and the parent can take it.
    drop(child);
    let lock = root
        .lock_writer()
        .expect("the lock is free once its holder has died");
    drop(lock);
}

#[test]
fn a_writer_lock_is_released_when_its_guard_is_dropped_in_the_same_process() {
    let suite = Suite::per_run_temp("writer-lock-same").expect("a private scratch suite");
    let root = AppRoot::new(&suite, APP).expect("app root");

    let first = root.lock_writer().expect("the first writer takes the lock");
    assert!(matches!(
        root.lock_writer(),
        Err(AppRootError::WriterBusy(_))
    ));
    drop(first);
    root.lock_writer()
        .expect("after the first writer is dropped a new writer takes the lock");
}
