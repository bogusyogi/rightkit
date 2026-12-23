use super::*;
use crate::test_support::{app_state, locked_label, plain_pool};
use rightkit_app_lock::AppLockRuntime;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const PATH: &str = "/nonexistent/dir/never-opened.sqlite";

fn state(runtime: AppLockRuntime, writer: bool) -> AppState {
    let conn = writer.then(|| Connection::open_in_memory().unwrap());
    app_state(runtime, conn, PATH)
}

/// A read pool of `cap` readers installed in `st`, with its temp folder and open count.
fn install_pool(st: &AppState, cap: usize) -> (tempfile::TempDir, ReadPool, Arc<AtomicUsize>) {
    let opens = Arc::new(AtomicUsize::new(0));
    let (dir, pool) = plain_pool(cap, opens.clone());
    *st.reader.lock().unwrap() = Some(pool.clone());
    (dir, pool, opens)
}

#[test]
fn locked_reader_helper_returns_locked_and_never_opens_a_reader() {
    // Reader absent + lock engaged: must NOT reopen (open_reader would fetch
    // the key) and must NOT fall back to the writer.
    let st = state(AppLockRuntime::locked(None), true);
    let mut ran = false;
    let r = with_reader_gated(&st, "t", |_| {
        ran = true;
        Ok(())
    });
    assert_eq!(r.unwrap_err(), locked_label());
    assert!(!ran);
    assert!(st.reader.lock().unwrap().is_none(), "reader must stay None");
}

#[test]
fn unavailable_lock_counts_as_locked() {
    let st = state(AppLockRuntime::unavailable(true, "no hello".into()), false);
    assert_eq!(
        with_reader_gated(&st, "t", |_| Ok(())).unwrap_err(),
        locked_label()
    );
    assert_eq!(
        with_writer_gated(&st, |_| Ok(())).unwrap_err(),
        locked_label()
    );
}

#[test]
fn locked_writer_helpers_return_locked_error() {
    let st = state(AppLockRuntime::locked(None), false);
    assert_eq!(
        with_writer_gated(&st, |_| Ok(())).unwrap_err(),
        locked_label()
    );
    assert_eq!(
        with_writer_mut_gated(&st, |_| Ok(())).unwrap_err(),
        locked_label()
    );
    assert!(
        st.inner.lock().unwrap().conn.is_none(),
        "writer must stay closed"
    );
}

#[test]
fn locked_even_if_writer_conn_lingers() {
    let st = state(AppLockRuntime::locked(None), true);
    assert_eq!(
        with_writer_gated(&st, |_| Ok(())).unwrap_err(),
        locked_label()
    );
}

#[test]
fn unlocked_reader_and_writer_work_and_disabled_reports_not_open() {
    let st = state(AppLockRuntime::unlocked(), true);
    let _pool = install_pool(&st, 1);
    assert!(with_reader_gated(&st, "t", |_| Ok(1)).is_ok());
    assert!(with_writer_gated(&st, |_| Ok(1)).is_ok());
    let st = state(AppLockRuntime::disabled(), false);
    assert_eq!(
        with_writer_gated(&st, |_| Ok(())).unwrap_err(),
        "database not open"
    );
}

#[test]
fn locked_app_never_obtains_or_opens_a_pooled_connection() {
    let st = state(AppLockRuntime::locked(None), false);
    let (_dir, pool, opens) = install_pool(&st, 3);
    let mut ran = false;
    let r = with_reader_gated(&st, "t", |_| {
        ran = true;
        Ok(())
    });
    assert_eq!(r.unwrap_err(), locked_label());
    assert!(!ran);
    assert_eq!(
        (pool.total_len(), pool.idle_len()),
        (1, 1),
        "no connection checked out or opened"
    );
    assert_eq!(opens.load(Ordering::SeqCst), 1);
}

#[test]
fn lock_while_reader_checked_out_closes_it_on_return_and_nothing_reopens() {
    let st = state(AppLockRuntime::unlocked(), true);
    let (_dir, pool, opens) = install_pool(&st, 3);
    let held = pool.get().unwrap();
    // What `app_lock_transition::engine_lock` does: publish locked, then close the pool.
    *st.app_lock.lock().unwrap() = AppLockRuntime::locked(None);
    // A reader is still out: the wait times out, so the caller keeps the store lock.
    assert!(
        close_reader_pool_within(&st, std::time::Duration::from_millis(50)).is_err(),
        "a checked-out reader makes the close report a timeout"
    );
    assert!(st.reader.lock().unwrap().is_none(), "handle dropped");
    assert_eq!(
        (pool.total_len(), pool.idle_len()),
        (1, 0),
        "idle closed, checked-out finishes"
    );
    held.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))
        .unwrap();
    drop(held);
    assert_eq!(
        (pool.total_len(), pool.idle_len()),
        (0, 0),
        "closed on return, not pooled"
    );
    assert!(pool.get().is_err());
    assert_eq!(
        with_reader_gated(&st, "t", |_| Ok(())).unwrap_err(),
        locked_label()
    );
    assert_eq!(opens.load(Ordering::SeqCst), 1, "nothing reopened");
    assert!(st.reader.lock().unwrap().is_none());
}

/// 1 when the closure ran on the writer (it owns table `w`), 0 on a pooled reader.
fn on_writer(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE name = 'w'",
        [],
        |r| r.get(0),
    )
    .map_err(|e| e.to_string())
}

fn marked_writer_state(runtime: AppLockRuntime) -> AppState {
    let st = state(runtime, true);
    st.inner
        .lock()
        .unwrap()
        .conn
        .as_ref()
        .unwrap()
        .execute_batch("CREATE TABLE w (x INTEGER);")
        .unwrap();
    st
}

fn no_open(_: &str) -> Option<ReadPool> {
    None
}

#[test]
fn busy_pool_read_waits_for_a_reader_and_is_not_served_by_the_writer() {
    let st = marked_writer_state(AppLockRuntime::unlocked());
    let (_dir, pool, _) = install_pool(&st, 1);
    let held = pool.get().unwrap(); // the only reader is busy
    let started = std::time::Instant::now();
    let seen = std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(held);
        });
        with_reader_gated_using(
            &st,
            "t",
            std::time::Duration::from_secs(5),
            no_open,
            on_writer,
        )
    });
    assert_eq!(seen, Ok(0), "served by the pool, not the writer");
    assert!(started.elapsed() >= std::time::Duration::from_millis(150));
}

#[test]
fn busy_pool_read_falls_back_to_the_writer_after_the_bound() {
    let st = marked_writer_state(AppLockRuntime::unlocked());
    let (_dir, pool, _) = install_pool(&st, 1);
    let _held = pool.get().unwrap();
    let r = with_reader_gated_using(
        &st,
        "t",
        std::time::Duration::from_millis(50),
        no_open,
        on_writer,
    );
    assert_eq!(r, Ok(1), "timed wait expired: writer serves, no new error");
}

#[test]
fn absent_pool_read_still_works_through_the_writer() {
    let st = marked_writer_state(AppLockRuntime::unlocked());
    let r = with_reader_gated_using(
        &st,
        "t",
        std::time::Duration::from_millis(50),
        no_open,
        on_writer,
    );
    assert_eq!(r, Ok(1));
    assert!(st.reader.lock().unwrap().is_none());
}

#[test]
fn locked_app_opens_nothing_for_reads_or_warm_up() {
    let opens = AtomicUsize::new(0);
    let counting = |_: &str| {
        opens.fetch_add(1, Ordering::SeqCst);
        None
    };
    let st = marked_writer_state(AppLockRuntime::locked(None));
    let r = with_reader_gated_using(
        &st,
        "t",
        std::time::Duration::from_millis(50),
        counting,
        on_writer,
    );
    assert_eq!(r.unwrap_err(), locked_label());
    warm_with(&st, counting);
    assert_eq!(opens.load(Ordering::SeqCst), 0, "no pool open attempted");
    assert!(st.reader.lock().unwrap().is_none());
}

#[test]
fn warm_up_creates_the_pool_once_when_unlocked() {
    let st = marked_writer_state(AppLockRuntime::unlocked());
    let (_dir, pool) = plain_pool(1, Arc::default());
    warm_with(&st, |_| Some(pool.clone()));
    assert!(st.reader.lock().unwrap().is_some());
    // Writer closed (open failed): warm-up must not open a pool.
    let st = state(AppLockRuntime::unlocked(), false);
    warm_with(&st, |_| panic!("must not open without a writer"));
    assert!(st.reader.lock().unwrap().is_none());
}

#[test]
fn lazy_pool_creation_does_not_wait_on_a_writer_mutex_the_caller_holds() {
    use std::sync::mpsc;
    use std::time::Duration;
    let st = Arc::new(state(AppLockRuntime::unlocked(), true));
    let (_dir, pool) = plain_pool(1, Arc::default());
    let (tx, rx) = mpsc::channel();
    let worker = st.clone();
    std::thread::spawn(move || {
        // The same thread owns the writer mutex AND uses a reader helper
        // while the pool is absent: this used to lock `inner` again.
        let _writer = worker.inner.lock().unwrap();
        let seen = Mutex::new(String::new());
        let r = with_reader_gated_using(
            &worker,
            "t",
            Duration::from_millis(200),
            |path| {
                *seen.lock().unwrap() = path.to_string();
                Some(pool.clone())
            },
            |_| Ok(5),
        );
        let _ = tx.send((r, seen.into_inner().unwrap()));
    });
    let (r, path) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("reader helper must not block on the writer mutex it already holds");
    assert_eq!(r.unwrap(), 5);
    assert_eq!(path, PATH);
    assert!(st.reader.lock().unwrap().is_some(), "pool was created");
}

#[test]
fn db_path_follows_the_writer_path_and_never_needs_the_writer_mutex() {
    let st = state(AppLockRuntime::unlocked(), true);
    st.inner.lock().unwrap().path = "/other/place.sqlite".into();
    // Not refreshed until a writer helper (or the warm-up) sees the new path.
    assert_eq!(db_path_nowait(&st), PATH);
    with_writer_gated(&st, |_| Ok(())).unwrap();
    assert_eq!(db_path_nowait(&st), "/other/place.sqlite");
    let _held = st.inner.lock().unwrap();
    assert_eq!(db_path_nowait(&st), "/other/place.sqlite");
    set_db_path(&st, "");
    assert_eq!(
        db_path_nowait(&st),
        "/other/place.sqlite",
        "empty is ignored"
    );
}

#[test]
fn unknown_path_creates_no_pool_and_the_read_uses_the_writer() {
    let st = marked_writer_state(AppLockRuntime::unlocked());
    *st.db_path.write().unwrap() = String::new();
    let r = with_reader_gated_using(
        &st,
        "t",
        std::time::Duration::from_millis(50),
        |_| panic!("must not open a pool without a path"),
        on_writer,
    );
    assert_eq!(r, Ok(1), "served by the writer");
    assert!(st.reader.lock().unwrap().is_none());
}
