//! The first opens of a process, on several threads at once. SQLite reports itself initialized before SQLCipher's own
//! start has run, and a key applied in between was refused. One process has one first open, so each round is a child.
#![cfg(feature = "cipher")]

use rightkit_db::{DbOptions, Zeroizing};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const CHILD: &str = "RK_DB_FIRST_OPEN_CHILD";
const TEST: &str = "a_key_is_accepted_while_another_thread_makes_the_first_open";

// In memory, so that nothing but SQLite's own start stands between the threads. Without the wait, 51 of 8000 processes
// were refused or crashed on a Mac. A process starts far slower on Windows.
const ROUNDS: usize = if cfg!(windows) { 40 } else { 1500 };

fn first_opens() {
    let waiting = Arc::new(AtomicUsize::new(8));
    let threads: Vec<_> = (0..8)
        .map(|n| {
            let mut options = DbOptions::new("unused.sqlite");
            if n % 2 == 1 {
                options.key = Some(Zeroizing::new("YWJjZA==".to_string()));
            }
            let waiting = Arc::clone(&waiting);
            std::thread::spawn(move || {
                waiting.fetch_sub(1, Ordering::SeqCst);
                while waiting.load(Ordering::SeqCst) > 0 {
                    std::hint::spin_loop();
                }
                options.open_in_memory().map(drop)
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
    for round in 0..ROUNDS {
        let child = Command::new(&program)
            .args(["--exact", TEST])
            .env(CHILD, "1")
            .output()
            .expect("start a child");
        assert!(
            child.status.success(),
            "round {round}, {}: {}",
            child.status,
            String::from_utf8_lossy(&child.stdout)
        );
    }
}
