#![cfg(unix)]

use super::{posix::lock_type, Mode};

#[test]
fn record_lock_types_survive_the_c_short_cast_and_stay_distinct() {
    // libc types the constants `c_short` (Apple) or `c_int` (Linux); `flock.l_type` is
    // `c_short` on both, so the cast must not change either value.
    assert_eq!(
        i64::from(lock_type(Mode::Exclusive)),
        i64::from(libc::F_WRLCK)
    );
    assert_eq!(i64::from(lock_type(Mode::Shared)), i64::from(libc::F_RDLCK));
    assert_ne!(lock_type(Mode::Exclusive), lock_type(Mode::Shared));
}
