use std::os::raw::c_int;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

static FLAG: OnceLock<&'static AtomicBool> = OnceLock::new();

static PIPE_READ: AtomicI32 = AtomicI32::new(-1);
static PIPE_WRITE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_stop(_signal: c_int) {
    if let Some(flag) = FLAG.get() {
        flag.store(true, Ordering::SeqCst);
    }
    let fd = PIPE_WRITE.load(Ordering::SeqCst);
    if fd >= 0 {
        let byte = 1u8;
        // SAFETY: write(2) is async-signal-safe; `fd` is the self-pipe's write end, which is never
        // closed; the pointer is one valid byte on this stack.
        unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
    }
}

pub fn install(flag: &'static AtomicBool) {
    if FLAG.set(flag).is_err() {
        return;
    }
    let mut fds: [c_int; 2] = [-1; 2];
    // SAFETY: `pipe` writes two descriptors into the two-int array.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } == 0 {
        PIPE_READ.store(fds[0], Ordering::SeqCst);
        PIPE_WRITE.store(fds[1], Ordering::SeqCst);
    }
    let handler = on_stop as extern "C" fn(c_int) as libc::sighandler_t;
    // SAFETY: `on_stop` is an `extern "C" fn(c_int)` that calls only async-signal-safe functions
    // (an atomic store and write(2)) and lives for the whole process.
    unsafe { libc::signal(libc::SIGTERM, handler) };
    // SAFETY: as for SIGTERM above.
    unsafe { libc::signal(libc::SIGINT, handler) };
}

pub fn wait() -> bool {
    let fd = PIPE_READ.load(Ordering::SeqCst);
    if fd < 0 {
        return false;
    }
    let mut byte = 0u8;
    // SAFETY: `fd` is the self-pipe's read end, never closed; the pointer is one valid byte.
    unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
    true
}
