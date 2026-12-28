//! Dead shares against the shared volume workers. One test: the workers belong to the process.

use std::sync::{Arc, Mutex, mpsc};

use rightkit_disk_cleanup::volumes::{MAX_WORKERS, answer_in_time_for, answer_in_time_remote};

#[test]
fn dead_shares_leave_workers_for_local_drives() {
    // Held until `release` is dropped, as a query of a dead share is held by the system.
    let (release, hang) = mpsc::channel::<()>();
    let hang = Arc::new(Mutex::new(hang));
    std::thread::scope(|scope| {
        for share in 0..MAX_WORKERS {
            let hang = hang.clone();
            scope.spawn(move || {
                let answer = answer_in_time_remote(&format!("dead-{share}"), move || {
                    let _ = hang.lock().map(|hang| hang.recv());
                });
                assert!(answer.is_none());
            });
        }
    });
    assert_eq!(answer_in_time_for("local", || 1), Some(1));
    drop(release);
}
