//! Key rotation against the read pool: no reader may be open on the old key when it changes.

use super::maintenance::rotate_db_key_with;
use crate::test_support::{app_state, open_db, plain_pool};
use rightkit_app_lock::AppLockRuntime;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn rekey_waits_for_checked_out_readers_and_swaps_in_a_new_pool() {
    let (_dir, conn, path) = open_db();
    let state = app_state(AppLockRuntime::unlocked(), Some(conn), &path);
    let (_old_dir, old) = plain_pool(1, Arc::new(AtomicUsize::new(0)));
    let (_new_dir, fresh) = plain_pool(1, Arc::new(AtomicUsize::new(0)));
    let held = old.get_timeout(Duration::from_secs(1)).unwrap().unwrap();
    *state.reader.lock().unwrap() = Some(old.clone());
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(held);
    });

    let old_at_rekey = old.clone();
    rotate_db_key_with(
        &state,
        Duration::from_secs(10),
        |_, _| {
            // Drained and closed before the key changes, and the slot stays held.
            assert_eq!((old_at_rekey.total_len(), old_at_rekey.idle_len()), (0, 0));
            assert!(old_at_rekey.get().is_err());
            assert!(state.reader.try_lock().is_err());
            Ok(None)
        },
        move |_| Some(fresh),
    )
    .unwrap();
    releaser.join().unwrap();

    let slot = state.reader.lock().unwrap();
    assert!(slot.as_ref().is_some_and(|pool| pool.get().is_ok()));
    assert!(old.get().is_err(), "the old-key pool stays closed");
}
