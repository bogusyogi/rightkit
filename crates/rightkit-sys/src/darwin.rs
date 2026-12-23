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
