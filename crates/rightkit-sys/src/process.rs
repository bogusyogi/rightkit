use std::sync::OnceLock;

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

static HOOK: OnceLock<fn()> = OnceLock::new();

extern "C" fn run_hook() {
    if let Some(hook) = HOOK.get() {
        hook();
    }
}

pub fn on_exit(hook: fn()) -> bool {
    if HOOK.set(hook).is_err() {
        return false;
    }
    // SAFETY: `run_hook` is a plain `extern "C" fn()` that lives for the whole process.
    unsafe { atexit(run_hook) == 0 }
}

#[cfg(windows)]
pub fn handle_count() -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessHandleCount(process: *mut std::ffi::c_void, count: *mut u32) -> i32;
    }
    let mut count = 0u32;
    // SAFETY: the current-process handle is a constant that needs no close, and `count` is a valid
    // out-pointer.
    let answered = unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
    (answered != 0).then_some(u64::from(count))
}

#[cfg(target_os = "macos")]
pub fn handle_count() -> Option<u64> {
    const PROC_PIDLISTFDS: libc::c_int = 1;
    const FD_BYTES: usize = 8;
    let pid = libc::c_int::try_from(std::process::id()).ok()?;
    // SAFETY: a null buffer of size 0 only asks how many bytes the list needs.
    let wanted = unsafe { libc::proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    let mut list = vec![0u8; usize::try_from(wanted).ok().filter(|bytes| *bytes > 0)?];
    // SAFETY: `list` is writable for exactly the length passed.
    let filled =
        unsafe { libc::proc_pidinfo(pid, PROC_PIDLISTFDS, 0, list.as_mut_ptr().cast(), wanted) };
    let filled = usize::try_from(filled).ok().filter(|bytes| *bytes > 0)?;
    Some((filled / FD_BYTES) as u64)
}

#[cfg(target_os = "linux")]
pub fn handle_count() -> Option<u64> {
    let open = std::fs::read_dir("/proc/self/fd").ok()?.count();
    Some(open.saturating_sub(1) as u64)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn handle_count() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::on_exit;
    use std::process::Command;

    // Set only on the child process that the exit-hook test starts, never on this process.
    const CHILD_GATE: &str = "RIGHTKIT_SYS_F10_EXIT_CHILD";
    const MARKER: &str = "RIGHTKIT_SYS_F10_EXIT_HOOK_RAN";

    fn exit_marker() {
        println!("{MARKER}");
    }

    // Runs only inside the child process started below; in a normal test run it passes at once.
    #[test]
    fn exit_hook_child() {
        if std::env::var_os(CHILD_GATE).is_none() {
            return;
        }
        assert!(on_exit(exit_marker), "the first hook is registered");
        assert!(!on_exit(exit_marker), "a second hook is refused");
    }

    #[test]
    fn exit_hook_runs_at_process_exit_and_only_one_is_accepted() {
        let exe = std::env::current_exe().expect("test binary path");
        let output = Command::new(exe)
            .args([
                "--exact",
                "process::tests::exit_hook_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_GATE, "1")
            .output()
            .expect("child test binary starts");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "child failed: {stdout}");
        assert!(
            stdout.contains(MARKER),
            "the exit hook did not run: {stdout}"
        );
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn handle_count_rises_while_a_file_is_open() {
        let before = super::handle_count().expect("this platform counts handles");
        let file = std::fs::File::open(std::env::current_exe().expect("test binary path"))
            .expect("the test binary opens");
        let during = super::handle_count().expect("this platform counts handles");
        assert!(
            during > before,
            "{before} handles before the open, {during} while it is held"
        );
        drop(file);
    }
}
