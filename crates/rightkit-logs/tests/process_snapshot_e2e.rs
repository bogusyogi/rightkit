//! rightkit#1279 acceptance: snapshot a real child process, see its counters change, and tell a
//! restarted process from the remembered one by its start time.
//!
//! The child is this test binary run again with `CHILD_ENV` set; it waits for a line on stdin
//! before it does its work, so both snapshots are taken at known points.
#![cfg(any(windows, target_os = "macos"))]

use rightkit_logs::system::process::{
    snapshot_identity, snapshot_pid, ProcessIdentity, ProcessSnapshot,
};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const CHILD_ENV: &str = "RIGHTKIT_LOGS_SNAPSHOT_CHILD";
const MEMORY: usize = 64 * 1024 * 1024;
const WRITTEN: usize = 8 * 1024 * 1024;
const FILES: usize = 64;
const THREADS: usize = 4;

fn say(marker: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{marker}").unwrap();
    out.flush().unwrap();
}

fn wait_line() {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
}

/// The child body. As an ordinary test run (no `CHILD_ENV`) it does nothing.
#[test]
fn snapshot_child() {
    let Some(dir) = std::env::var_os(CHILD_ENV) else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    say("CHILD-READY");
    wait_line();

    let memory = std::hint::black_box(vec![7u8; MEMORY]);
    let mut big = std::fs::File::create(dir.join("written.bin")).unwrap();
    big.write_all(&memory[..WRITTEN]).unwrap();
    big.sync_all().unwrap();
    let files: Vec<std::fs::File> = (0..FILES)
        .map(|n| std::fs::File::create(dir.join(format!("open-{n}"))).unwrap())
        .collect();
    let (release, parked) = std::sync::mpsc::channel::<()>();
    let parked = std::sync::Arc::new(std::sync::Mutex::new(parked));
    let threads: Vec<_> = (0..THREADS)
        .map(|_| {
            let parked = parked.clone();
            std::thread::spawn(move || {
                let _ = parked.lock().unwrap().recv();
            })
        })
        .collect();
    let cpu = || snapshot_pid(std::process::id()).unwrap().cpu_seconds;
    let start = cpu();
    let mut spin = 0u64;
    while cpu() - start < 0.25 {
        for n in 0..1_000_000u64 {
            spin = std::hint::black_box(spin.wrapping_add(n));
        }
    }
    say("CHILD-WORKED");
    wait_line();

    drop(release);
    for thread in threads {
        thread.join().unwrap();
    }
    drop(files);
    drop(std::hint::black_box(memory));
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Worker {
    fn spawn(dir: &std::path::Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "snapshot_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut worker = Self {
            child,
            stdin,
            stdout,
        };
        worker.expect("CHILD-READY");
        worker
    }

    fn expect(&mut self, marker: &str) {
        let mut line = String::new();
        loop {
            line.clear();
            let read = self.stdout.read_line(&mut line).unwrap();
            assert!(read > 0, "the child ended before {marker}");
            if line.contains(marker) {
                return;
            }
        }
    }

    fn go(&mut self) {
        self.stdin.write_all(b"go\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn again(identity: &ProcessIdentity) -> ProcessSnapshot {
    snapshot_identity(identity)
        .unwrap()
        .expect("the child is still the same process")
}

#[test]
fn a_child_is_measured_and_a_restart_is_not_mistaken_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Worker::spawn(dir.path());
    let before = snapshot_pid(first.pid()).unwrap();
    assert_eq!(before.identity.pid, first.pid());
    assert!(before.identity.start_unix_ms.is_some());

    first.go();
    first.expect("CHILD-WORKED");
    let after = again(&before.identity);

    assert!(after.cpu_seconds - before.cpu_seconds >= 0.1);
    assert!(after.footprint_bytes >= before.footprint_bytes + MEMORY as u64 / 2);
    assert!(after.resident_bytes > before.resident_bytes);
    assert!(
        after.disk_write_bytes.unwrap() >= before.disk_write_bytes.unwrap() + WRITTEN as u64 / 2
    );
    assert!(after.thread_count.unwrap() > before.thread_count.unwrap());
    assert!(after.handle_count.unwrap() >= before.handle_count.unwrap() + FILES as u32);

    // The child exits and is reaped: its identity no longer names a process.
    first.go();
    assert!(first.child.wait().unwrap().success());
    assert_eq!(snapshot_identity(&before.identity).unwrap(), None);

    // A restart. The OS cannot be made to hand out the old pid again, so put the old start time
    // on the new process's pid, which is exactly what a reused pid looks like.
    let second = Worker::spawn(dir.path());
    let fresh = snapshot_pid(second.pid()).unwrap();
    assert_ne!(
        (fresh.identity.start_major, fresh.identity.start_minor),
        (before.identity.start_major, before.identity.start_minor)
    );
    let reused = ProcessIdentity {
        pid: second.pid(),
        ..before.identity.clone()
    };
    assert_eq!(snapshot_identity(&reused).unwrap(), None);
    assert!(snapshot_identity(&fresh.identity).unwrap().is_some());
}
