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

#[cfg(test)]
mod tests {
    use super::{install, wait};
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};

    // Set only on the child process that the wait-before-install test starts.
    const CHILD_GATE: &str = "RIGHTKIT_SYS_F10_WAIT_CHILD";

    // The install is once per process, so this test owns it: the second flag must stay clear.
    #[test]
    fn a_stop_signal_sets_only_the_first_installed_flag_and_wakes_wait() {
        static FIRST: AtomicBool = AtomicBool::new(false);
        static SECOND: AtomicBool = AtomicBool::new(false);
        install(&FIRST);
        install(&SECOND);
        // SAFETY: raise(3) delivers the signal to this thread, and the handler has returned when it does.
        assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0);
        assert!(
            FIRST.load(Ordering::SeqCst),
            "SIGINT sets the installed flag"
        );
        assert!(!SECOND.load(Ordering::SeqCst), "a refused flag stays clear");
        assert!(wait(), "the self-pipe holds the byte the handler wrote");
        // SAFETY: as above, for SIGTERM.
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        assert!(FIRST.load(Ordering::SeqCst));
        assert!(wait(), "SIGTERM writes a second byte");
    }

    // Runs only inside the child process started below; in a normal test run it passes at once.
    #[test]
    fn wait_without_an_install_returns_false_at_once() {
        if std::env::var_os(CHILD_GATE).is_none() {
            return;
        }
        assert!(!wait());
    }

    #[test]
    fn wait_reports_false_in_a_process_that_never_installed_a_handler() {
        let exe = std::env::current_exe().expect("test binary path");
        let output = Command::new(exe)
            .args([
                "--exact",
                "stop_signal::tests::wait_without_an_install_returns_false_at_once",
                "--test-threads=1",
            ])
            .env(CHILD_GATE, "1")
            .output()
            .expect("child test binary starts");
        assert!(
            output.status.success(),
            "child failed: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
