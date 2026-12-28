//! Dead shares against the shared volume workers. The workers belong to the process, so the
//! tests take turns.

use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use rightkit_disk_cleanup::volumes::{
    MAX_WORKERS, answer_in_time, answer_in_time_for, answer_in_time_remote, worker_counts,
};

/// One test's turn at the workers, starting once an earlier test's released workers have ended.
fn alone() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = Instant::now() + Duration::from_secs(10);
    while worker_counts().0 != 0 {
        assert!(Instant::now() < deadline, "released workers did not end");
        std::thread::sleep(Duration::from_millis(10));
    }
    turn
}

/// A query blocked for as long as `release` is held.
fn dead_share() -> (mpsc::Sender<()>, impl FnOnce() + Send + 'static) {
    let (release, hang) = mpsc::channel::<()>();
    (release, move || {
        let _ = hang.recv();
    })
}

#[test]
fn a_dead_share_is_given_up_on_after_two_seconds() {
    let _turn = alone();
    let (_release, query) = dead_share();
    let started = Instant::now();
    assert_eq!(answer_in_time_remote("silent", query), None);
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(2)..Duration::from_secs(4)).contains(&waited),
        "{waited:?}"
    );
}

#[test]
fn asking_about_a_dead_mount_again_starts_no_second_worker() {
    let _turn = alone();
    let (_release, query) = dead_share();
    assert_eq!(answer_in_time_for("stuck", query), None);
    // A second worker would answer at once.
    assert_eq!(answer_in_time_for("stuck", || 1), None);
    assert_eq!(worker_counts().0, 1);
}

#[test]
fn no_more_than_the_cap_of_workers_run_at_once() {
    let _turn = alone();
    let mut held = Vec::new();
    std::thread::scope(|scope| {
        for _ in 0..MAX_WORKERS {
            let (release, query) = dead_share();
            held.push(release);
            scope.spawn(move || assert_eq!(answer_in_time(query), None));
        }
    });
    // One more worker would answer at once.
    assert_eq!(answer_in_time(|| 1), None);
    assert_eq!(worker_counts().0, MAX_WORKERS);
}

#[test]
fn dead_shares_leave_workers_for_local_drives() {
    let _turn = alone();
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
