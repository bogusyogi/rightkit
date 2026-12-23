use std::ffi::{CStr, c_char, c_void};

unsafe extern "C" {
    fn notify_register_check(name: *const c_char, token: *mut i32) -> u32;
    fn notify_check(token: i32, changed: *mut i32) -> u32;
    fn notify_register_file_descriptor(
        name: *const c_char,
        fd: *mut i32,
        flags: i32,
        token: *mut i32,
    ) -> u32;
    fn mach_task_self() -> u32;
    fn task_info(task: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
}

#[derive(Clone, Copy, Debug)]
pub struct Registration {
    pub token: i32,
    pub fd: Option<i32>,
}

pub fn notify_register(name: &CStr) -> Option<Registration> {
    let mut token = 0i32;
    let mut fd = -1i32;
    // SAFETY: `name` is NUL-terminated and outlives the call; `fd` and `token` are valid i32
    // out-pointers.
    let status = unsafe { notify_register_file_descriptor(name.as_ptr(), &mut fd, 0, &mut token) };
    let have_fd = status == 0 && fd >= 0;
    if have_fd {
        // SAFETY: `fd` is the descriptor `notify` just returned and this process owns; F_SETFL
        // with O_NONBLOCK (4) takes one int argument.
        unsafe {
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        }
    } else {
        // SAFETY: `name` is NUL-terminated and outlives the call; `token` is a valid out-pointer.
        if unsafe { notify_register_check(name.as_ptr(), &mut token) } != 0 {
            return None;
        }
    }
    let mut changed = 0i32;
    // SAFETY: `token` was just registered; `changed` is a valid out-pointer.
    unsafe {
        notify_check(token, &mut changed);
    }
    Some(Registration {
        token,
        fd: have_fd.then_some(fd),
    })
}

pub fn notify_changed(token: i32) -> bool {
    let mut changed = 0i32;
    // SAFETY: `token` came from `notify_register`; `changed` is a valid out-pointer.
    let status = unsafe { notify_check(token, &mut changed) };
    status == 0 && changed != 0
}

#[derive(Clone, Copy, Debug)]
pub struct Readiness {
    pub fd: i32,
    pub readable: bool,
    pub broken: bool,
}

pub fn poll_readable(fds: &[i32], timeout_ms: i32) -> Vec<Readiness> {
    let mut entries: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    // SAFETY: `entries` is a live array of `len` pollfd structs that `poll` only writes `revents` into.
    let ready = unsafe {
        libc::poll(
            entries.as_mut_ptr(),
            entries.len() as libc::nfds_t,
            timeout_ms,
        )
    };
    if ready <= 0 {
        return Vec::new();
    }
    entries
        .iter()
        .map(|entry| Readiness {
            fd: entry.fd,
            readable: entry.revents & libc::POLLIN != 0,
            broken: entry.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0,
        })
        .collect()
}

pub fn drain(fd: i32) -> bool {
    let mut sink = [0u8; 64];
    loop {
        // SAFETY: `sink` is a live buffer and the length passed is its size; `fd` is a descriptor
        // the caller owns (a bad one only makes `read` fail).
        let n = unsafe { libc::read(fd, sink.as_mut_ptr().cast(), sink.len()) };
        if n == 0 {
            return true;
        }
        if n < 0 {
            return false;
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct TaskVmInfo {
    virtual_size: u64,
    region_count: i32,
    page_size: i32,
    resident_size: u64,
    resident_size_peak: u64,
    device: u64,
    device_peak: u64,
    internal: u64,
    internal_peak: u64,
    external: u64,
    external_peak: u64,
    reusable: u64,
    reusable_peak: u64,
    purgeable_volatile_pmap: u64,
    purgeable_volatile_resident: u64,
    purgeable_volatile_virtual: u64,
    compressed: u64,
    compressed_peak: u64,
    compressed_lifetime: u64,
    phys_footprint: u64,
}

const TASK_VM_INFO: i32 = 22;

pub fn task_memory() -> Option<(u64, u64)> {
    let mut info = TaskVmInfo::default();
    let mut count = (std::mem::size_of::<TaskVmInfo>() / 4) as u32;
    // SAFETY: `info` is a plain repr(C) struct exactly `count` 32-bit words long, and
    // `mach_task_self` returns this process's task port.
    let status = unsafe {
        task_info(
            mach_task_self(),
            TASK_VM_INFO,
            &mut info as *mut TaskVmInfo as *mut i32,
            &mut count,
        )
    };
    (status == 0).then_some((info.phys_footprint, info.resident_size))
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

pub fn screen_permissions() -> (bool, bool) {
    // SAFETY: both are argument-free queries with no side effect (no prompt, no state change).
    unsafe { (AXIsProcessTrusted(), CGPreflightScreenCaptureAccess()) }
}

type Id = *mut c_void;

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

pub fn set_application_icon(path: &CStr) {
    // SAFETY: the selectors and classes are AppKit's documented ones, each message is cast to the
    // exact signature it takes, `path` is NUL-terminated and outlives the calls, and every object is
    // used on the main thread (the caller's contract).
    unsafe {
        let raw = objc_msgSend as *const ();
        let send_class =
            std::mem::transmute::<*const (), unsafe extern "C" fn(Id, *const c_void) -> Id>(raw);
        let send_str = std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(Id, *const c_void, *const c_char) -> Id,
        >(raw);
        let send_obj = std::mem::transmute::<
            *const (),
            unsafe extern "C" fn(Id, *const c_void, Id) -> Id,
        >(raw);
        let send_void =
            std::mem::transmute::<*const (), unsafe extern "C" fn(Id, *const c_void, Id)>(raw);
        let send_none =
            std::mem::transmute::<*const (), unsafe extern "C" fn(Id, *const c_void)>(raw);
        let class = |name: &[u8]| objc_getClass(name.as_ptr() as *const c_char);
        let sel = |name: &[u8]| sel_registerName(name.as_ptr() as *const c_char);

        let alloc = send_class(class(b"NSImage\0"), sel(b"alloc\0"));
        let image = send_obj(
            alloc,
            sel(b"initWithContentsOfFile:\0"),
            send_str(
                class(b"NSString\0"),
                sel(b"stringWithUTF8String:\0"),
                path.as_ptr(),
            ),
        );
        if image.is_null() {
            return;
        }
        let shared = send_class(class(b"NSApplication\0"), sel(b"sharedApplication\0"));
        send_void(shared, sel(b"setApplicationIconImage:\0"), image);
        send_none(image, sel(b"release\0"));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        drain, notify_changed, notify_register, poll_readable, screen_permissions,
        set_application_icon, task_memory,
    };
    use std::ffi::{CString, c_char};

    unsafe extern "C" {
        fn notify_post(name: *const c_char) -> u32;
    }

    fn pipe() -> (i32, i32) {
        let mut fds = [-1i32; 2];
        // SAFETY: pipe(2) writes two descriptors into the two-int array.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        (fds[0], fds[1])
    }

    fn write_all(fd: i32, bytes: &[u8]) {
        // SAFETY: `bytes` is a live buffer of exactly the length passed.
        let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        assert_eq!(usize::try_from(written).ok(), Some(bytes.len()));
    }

    fn set_nonblocking(fd: i32) {
        // SAFETY: F_SETFL with O_NONBLOCK takes one int and changes only this descriptor's flags.
        assert_ne!(
            unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) },
            -1
        );
    }

    fn close(fd: i32) {
        // SAFETY: the test created `fd` and closes it exactly once.
        unsafe { libc::close(fd) };
    }

    #[test]
    fn a_posted_notification_wakes_its_descriptor_and_is_seen_once() {
        let name = CString::new(format!("com.rightkit.sys.f10.{}", std::process::id()))
            .expect("the name has no NUL");
        let registration = notify_register(&name).expect("registration succeeds");
        assert!(!notify_changed(registration.token), "nothing is posted yet");
        // SAFETY: `name` is NUL-terminated and lives across the call.
        assert_eq!(
            unsafe { notify_post(name.as_ptr()) },
            0,
            "notify_post succeeds"
        );
        let fd = registration.fd.expect("descriptor delivery is available");
        let ready = poll_readable(&[fd], 2000);
        assert!(
            ready.iter().any(|entry| entry.fd == fd && entry.readable),
            "the registered descriptor becomes readable"
        );
        assert!(
            notify_changed(registration.token),
            "the post is reported as a change"
        );
        assert!(
            !notify_changed(registration.token),
            "the check consumed the change"
        );
    }

    #[test]
    fn notify_changed_refuses_a_token_that_was_never_issued() {
        assert!(!notify_changed(-1));
    }

    #[test]
    fn poll_with_no_descriptors_reports_nothing() {
        assert!(poll_readable(&[], 0).is_empty());
    }

    #[test]
    fn poll_reports_nothing_for_an_idle_pipe_when_the_timeout_is_zero() {
        let (read, write) = pipe();
        assert!(poll_readable(&[read], 0).is_empty());
        close(read);
        close(write);
    }

    #[test]
    fn poll_reports_a_pipe_with_data_as_readable_and_not_broken() {
        let (read, write) = pipe();
        write_all(write, b"x");
        let ready = poll_readable(&[read], 1000);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].fd, read);
        assert!(ready[0].readable);
        assert!(!ready[0].broken);
        close(read);
        close(write);
    }

    #[test]
    fn poll_flags_a_pipe_whose_writer_has_closed_as_broken() {
        let (read, write) = pipe();
        close(write);
        let ready = poll_readable(&[read], 1000);
        assert_eq!(ready.len(), 1);
        assert!(ready[0].broken);
        close(read);
    }

    #[test]
    fn drain_reads_a_pipe_to_its_end_and_reports_end_of_file() {
        let (read, write) = pipe();
        // More than one 64-byte chunk, so the loop runs more than once.
        write_all(write, &[7u8; 1000]);
        close(write);
        assert!(drain(read), "the end of file is reported after the data");
        close(read);
    }

    #[test]
    fn drain_empties_a_pipe_whose_writer_is_open_and_reports_no_end_of_file() {
        let (read, write) = pipe();
        write_all(write, &[7u8; 100]);
        set_nonblocking(read);
        assert!(!drain(read), "an open writer means no end of file");
        assert!(poll_readable(&[read], 0).is_empty(), "the pipe was emptied");
        close(read);
        close(write);
    }

    #[test]
    fn drain_reports_failure_for_a_descriptor_that_is_not_open() {
        assert!(!drain(-1));
    }

    #[test]
    fn task_memory_footprint_rises_when_touched_memory_is_added() {
        let (before, resident_before) = task_memory().expect("task_info answers");
        assert!(before > 0);
        assert!(resident_before > 0);
        let block = std::hint::black_box(vec![1u8; 64 << 20]);
        let (during, resident_during) = task_memory().expect("task_info answers");
        assert!(
            during >= before + (32 << 20),
            "footprint {before} before, {during} with 64 MiB touched"
        );
        assert!(resident_during > resident_before);
        drop(block);
    }

    #[test]
    fn screen_permissions_gives_the_same_answer_on_repeated_queries() {
        // The query prompts for nothing and changes nothing, so two calls agree.
        assert_eq!(screen_permissions(), screen_permissions());
    }

    #[test]
    fn set_application_icon_returns_for_an_image_that_is_not_there() {
        // A missing file makes the image nil, so the call returns before it reaches NSApplication.
        let missing =
            CString::new("/nonexistent/rightkit-sys-f10/icon.icns").expect("the path has no NUL");
        set_application_icon(&missing);
    }
}
