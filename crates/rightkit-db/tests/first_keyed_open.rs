//! The first opens of a process, on several threads at once. SQLite reports itself initialized before SQLCipher's own
//! start has run, and a key applied in between was refused. One process has one first open, so each round is a child.
#![cfg(feature = "cipher")]

use rightkit_db::{DbOptions, Zeroizing};
use std::process::Command;
use std::sync::{Arc, Barrier};

const CHILD: &str = "RK_DB_FIRST_OPEN_CHILD";
const TEST: &str = "a_key_is_accepted_while_another_thread_makes_the_first_open";

fn first_opens() {
    let dir = tempfile::tempdir().expect("temp dir");
    let start = Arc::new(Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|n| {
            let mut options = DbOptions::new(dir.path().join(format!("{n}.sqlite")));
            if n % 2 == 1 {
                options.key = Some(Zeroizing::new("YWJjZA==".to_string()));
            }
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                options.open_writer().map(drop)
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("thread").expect("open");
    }
}

#[test]
fn a_key_is_accepted_while_another_thread_makes_the_first_open() {
    if std::env::var_os(CHILD).is_some() {
        return first_opens();
    }
    let program = std::env::current_exe().expect("test program");
    for round in 0..60 {
        let child = Command::new(&program)
            .args(["--exact", TEST])
            .env(CHILD, "1")
            .output()
            .expect("start a child");
        assert!(
            child.status.success(),
            "round {round}: {}",
            String::from_utf8_lossy(&child.stdout)
        );
    }
}
