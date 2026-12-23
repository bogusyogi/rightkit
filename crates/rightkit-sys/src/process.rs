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
