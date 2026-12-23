//! The parent-death watchdog of a whole terminal session (macOS and Linux, CodeRight #448).
//!
//! An interactive shell puts its jobs in process groups of their own, so signalling the leader's
//! group misses them. The watchdog signals pids, and only pids it can prove are in the session.
//!
//! The proof: while any process is in session `S`, the kernel does not hand out pid `S` again. So
//! if a member recorded earlier (pid and start time) is still in session `S`, the session has
//! existed ever since, and whoever is in it is ours. The first record is taken while the leader is
//! still the supervisor's unreaped child. With no surviving record the watchdog exits and signals
//! nothing: a job all of whose recorded relatives died between two scans is not reached, and
//! neither is a process that left the session with `setsid`.
//!
//! Signals go through a pidfd on Linux 5.3 and newer. On macOS, and older Linux, the start time is
//! checked just before `kill`, which leaves the microsecond gap [`crate::identity`] describes.

use crate::process_unix::{fork_watchdog, WATCHDOG_GRACE_STEPS, WATCHDOG_STEP_NANOS};
use std::io;
use std::os::fd::RawFd;

const SCAN_MILLIS: libc::c_int = 250;
const MAX_IDS: usize = 65_536;
const MAX_MEMBERS: usize = 4096;

/// A process by pid and start time.
type Member = (libc::pid_t, u64);

/// Everything the watchdog writes to, allocated before the fork.
struct Buffers {
    /// Pids or descriptor numbers of the last listing.
    ids: Vec<libc::c_int>,
    bytes: Vec<u8>,
    found: Vec<Member>,
    found_len: usize,
    proven: Vec<Member>,
    proven_len: usize,
}

pub(crate) fn arm_session_watch(leader: libc::pid_t) -> io::Result<()> {
    // SAFETY: getpid has no preconditions.
    let supervisor = unsafe { libc::getpid() };
    let mut buffers = Buffers {
        ids: vec![0; MAX_IDS],
        bytes: vec![0; 16 * 1024],
        found: vec![(0, 0); MAX_MEMBERS],
        found_len: 0,
        proven: vec![(0, 0); MAX_MEMBERS],
        proven_len: 0,
    };
    fork_watchdog(|ack_read, ack_write| run(supervisor, leader, ack_read, ack_write, &mut buffers))
}

/// The watchdog process body. Never returns and never allocates.
fn run(
    supervisor: libc::pid_t,
    leader: libc::pid_t,
    ack_read: RawFd,
    ack_write: RawFd,
    buffers: &mut Buffers,
) -> ! {
    // SAFETY: only system calls and async-signal-safe libc calls, on descriptors and buffers
    // owned by this process; every path ends in `_exit`.
    unsafe {
        let report = |byte: u8| {
            libc::write(ack_write, (&byte as *const u8).cast(), 1);
            libc::close(ack_write);
        };
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::setsid();
        libc::chdir(c"/".as_ptr());
        close_all_but(ack_write, buffers);
        // 0, 1 and 2 are closed now; keep them from being reused for anything that matters.
        if libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) == 0 {
            libc::dup2(0, 1);
            libc::dup2(0, 2);
        }
        let _ = ack_read; // closed with the rest
        let Some(watch) = SupervisorWatch::new(supervisor) else {
            report(b'F');
            libc::_exit(1);
        };
        // The leader is unreaped while the supervisor waits for the report, so every member of
        // its session is ours now.
        if !buffers.scan(leader) {
            report(b'F');
            libc::_exit(1);
        }
        buffers.adopt();
        report(b'A');
        if buffers.proven_len == 0 {
            libc::_exit(0);
        }
        while !watch.gone_within(SCAN_MILLIS) {
            if !buffers.refresh(leader) {
                libc::_exit(0);
            }
        }
        if !buffers.refresh(leader) {
            libc::_exit(0);
        }
        buffers.signal(leader, libc::SIGTERM, supervisor);
        let step = libc::timespec {
            tv_sec: 0,
            tv_nsec: WATCHDOG_STEP_NANOS,
        };
        for _ in 0..WATCHDOG_GRACE_STEPS {
            libc::nanosleep(&step, std::ptr::null_mut());
            if !buffers.refresh(leader) {
                libc::_exit(0);
            }
        }
        buffers.signal(leader, libc::SIGKILL, supervisor);
        libc::_exit(0);
    }
}

/// Closes every descriptor but `keep`, so the watchdog never holds a terminal, pipe or lock open.
/// The list is read here, after the fork, so it misses nothing another thread opened.
fn close_all_but(keep: RawFd, buffers: &mut Buffers) {
    match list_descriptors(buffers) {
        Some(count) => {
            for &fd in &buffers.ids[..count] {
                if fd != keep {
                    // SAFETY: closing a descriptor of this process.
                    unsafe { libc::close(fd) };
                }
            }
        }
        None => {
            // SAFETY: getdtablesize has no preconditions.
            let limit = unsafe { libc::getdtablesize() }.clamp(3, 1 << 20);
            for fd in (0..limit).filter(|fd| *fd != keep) {
                // SAFETY: as above.
                unsafe { libc::close(fd) };
            }
        }
    }
}

impl Buffers {
    /// Fills `found` with the members of session `sid`. `false` when processes cannot be listed.
    fn scan(&mut self, sid: libc::pid_t) -> bool {
        self.found_len = 0;
        let Some(count) = list_processes(self) else {
            return false;
        };
        for index in 0..count {
            let pid = self.ids[index];
            if self.found_len == self.found.len() {
                break;
            }
            if let Some(started) = start_in_session(pid, sid) {
                self.found[self.found_len] = (pid, started);
                self.found_len += 1;
            }
        }
        true
    }

    fn adopt(&mut self) {
        std::mem::swap(&mut self.found, &mut self.proven);
        self.proven_len = self.found_len;
    }

    /// Scans again. `false` when the session is empty or cannot be proven to be the same one.
    fn refresh(&mut self, sid: libc::pid_t) -> bool {
        if !self.scan(sid) {
            return false;
        }
        let known = &self.proven[..self.proven_len];
        // Checked again after the whole scan, so the proof covers everything the scan saw.
        let proven = self.found[..self.found_len].iter().any(|member| {
            known.contains(member) && start_in_session(member.0, sid) == Some(member.1)
        });
        if proven {
            self.adopt();
        }
        proven
    }

    fn signal(&self, sid: libc::pid_t, signal: libc::c_int, supervisor: libc::pid_t) {
        // SAFETY: getpid has no preconditions.
        let own = unsafe { libc::getpid() };
        for &(pid, started) in &self.proven[..self.proven_len] {
            if pid > 1 && pid != own && pid != supervisor {
                signal_member(pid, started, sid, signal);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn signal_member(pid: libc::pid_t, started: u64, sid: libc::pid_t, signal: libc::c_int) {
    // SAFETY: raw system calls taking plain integers and a null siginfo.
    unsafe {
        let pidfd = libc::syscall(libc::SYS_pidfd_open, pid, 0) as libc::c_int;
        let no_pidfd = pidfd < 0 && *libc::__errno_location() == libc::ENOSYS;
        // Checked with the pidfd open: what it names cannot change any more.
        if start_in_session(pid, sid) == Some(started) {
            if pidfd >= 0 {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    pidfd,
                    signal,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                );
            } else if no_pidfd {
                libc::kill(pid, signal);
            }
        }
        if pidfd >= 0 {
            libc::close(pidfd);
        }
    }
}

#[cfg(target_os = "macos")]
fn signal_member(pid: libc::pid_t, started: u64, sid: libc::pid_t, signal: libc::c_int) {
    if start_in_session(pid, sid) == Some(started) {
        // SAFETY: kill takes two integers; `pid` is above 1.
        unsafe { libc::kill(pid, signal) };
    }
}

/// The start time of `pid` when it is in session `sid`.
#[cfg(target_os = "macos")]
fn start_in_session(pid: libc::pid_t, sid: libc::pid_t) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    // SAFETY: an all-zero `proc_bsdinfo` is a valid value (plain integers and char arrays).
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    // SAFETY: getsid takes a pid and returns -1 when it names no process.
    if written != size || unsafe { libc::getsid(pid) } != sid {
        return None;
    }
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// The start time of `pid` when it is in session `sid`: both from one read of `/proc/<pid>/stat`.
#[cfg(target_os = "linux")]
fn start_in_session(pid: libc::pid_t, sid: libc::pid_t) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    let mut path = [0u8; 32];
    let mut digits = [0u8; 12];
    let (mut rest, mut length) = (pid, 0);
    while rest > 0 {
        digits[length] = b'0' + (rest % 10) as u8;
        rest /= 10;
        length += 1;
    }
    path[..6].copy_from_slice(b"/proc/");
    for index in 0..length {
        path[6 + index] = digits[length - 1 - index];
    }
    path[6 + length..11 + length].copy_from_slice(b"/stat");
    let mut stat = [0u8; 1024];
    // SAFETY: `path` is NUL-terminated; the read stays inside `stat`.
    let read = unsafe {
        let fd = libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC);
        if fd < 0 {
            return None;
        }
        let read = libc::read(fd, stat.as_mut_ptr().cast(), stat.len());
        libc::close(fd);
        read
    };
    let stat = stat.get(..usize::try_from(read).ok()?)?;
    // `pid (comm) state ppid pgrp session ...`: comm may hold anything, so start after its ')'.
    let after = stat.iter().rposition(|byte| *byte == b')')? + 2;
    let mut fields = stat.get(after..)?.split(|byte| *byte == b' ');
    let number = |field: &[u8]| -> Option<u64> { std::str::from_utf8(field).ok()?.parse().ok() };
    let session = number(fields.nth(3)?)?;
    // Field 22, sixteen after the session.
    let started = number(fields.nth(15)?)?;
    (session == u64::try_from(sid).ok()?).then_some(started)
}

#[cfg(target_os = "macos")]
fn list_processes(buffers: &mut Buffers) -> Option<usize> {
    const PROC_ALL_PIDS: u32 = 1;
    let size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the buffer is writable for the byte count passed.
    let written = unsafe {
        libc::proc_listpids(
            PROC_ALL_PIDS,
            0,
            buffers.ids.as_mut_ptr().cast(),
            (buffers.ids.len() * size) as libc::c_int,
        )
    };
    (written > 0).then(|| (written as usize / size).min(buffers.ids.len()))
}

#[cfg(target_os = "macos")]
fn list_descriptors(buffers: &mut Buffers) -> Option<usize> {
    const PROC_PIDLISTFDS: libc::c_int = 1;
    // One `struct proc_fdinfo { int32 fd; uint32 type; }`.
    const ENTRY: usize = 8;
    // SAFETY: the buffer is writable for the byte count passed.
    let written = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            PROC_PIDLISTFDS,
            0,
            buffers.bytes.as_mut_ptr().cast(),
            buffers.bytes.len() as libc::c_int,
        )
    };
    let written = usize::try_from(written).ok()?;
    // A full buffer may be a cut list.
    if written == 0 || written + ENTRY > buffers.bytes.len() {
        return None;
    }
    // `ids` is far longer than the entries `bytes` can hold, so none is left out.
    let (entries, _) = buffers.bytes[..written].as_chunks::<ENTRY>();
    let count = entries.len();
    for (id, entry) in buffers.ids.iter_mut().zip(entries) {
        *id = libc::c_int::from_ne_bytes([entry[0], entry[1], entry[2], entry[3]]);
    }
    Some(count)
}

#[cfg(target_os = "linux")]
fn list_processes(buffers: &mut Buffers) -> Option<usize> {
    list_numbers(c"/proc", buffers)
}

#[cfg(target_os = "linux")]
fn list_descriptors(buffers: &mut Buffers) -> Option<usize> {
    list_numbers(c"/proc/self/fd", buffers)
}

/// The numeric entry names of `directory`, read with `getdents64` (`readdir` allocates).
#[cfg(target_os = "linux")]
fn list_numbers(directory: &std::ffi::CStr, buffers: &mut Buffers) -> Option<usize> {
    // SAFETY: a NUL-terminated path.
    let fd = unsafe {
        libc::open(
            directory.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let mut count = 0;
    let complete = loop {
        // SAFETY: the buffer is writable for its length.
        let read = unsafe {
            libc::syscall(
                libc::SYS_getdents64,
                fd,
                buffers.bytes.as_mut_ptr(),
                buffers.bytes.len(),
            )
        };
        if read <= 0 {
            break read == 0;
        }
        let mut at = 0;
        // struct linux_dirent64 { u64 ino; i64 off; u16 reclen; u8 type; char name[]; }
        while at + 19 < read as usize {
            let length =
                u16::from_ne_bytes([buffers.bytes[at + 16], buffers.bytes[at + 17]]) as usize;
            if length == 0 {
                break;
            }
            let name = buffers.bytes[at + 19..at + length]
                .split(|byte| *byte == 0)
                .next()
                .unwrap_or_default();
            if let Some(number) = std::str::from_utf8(name)
                .ok()
                .and_then(|name| name.parse::<libc::c_int>().ok())
            {
                if count < buffers.ids.len() {
                    buffers.ids[count] = number;
                    count += 1;
                }
            }
            at += length;
        }
    };
    // SAFETY: closing the descriptor opened above.
    unsafe { libc::close(fd) };
    // The listing's own descriptor is among `/proc/self/fd`; closing it again is harmless.
    complete.then_some(count)
}

/// Waits for the supervisor to exit: a kqueue knote (macOS) or a pidfd (Linux).
struct SupervisorWatch {
    #[cfg(target_os = "macos")]
    queue: RawFd,
    #[cfg(target_os = "linux")]
    pidfd: RawFd,
    #[cfg(target_os = "linux")]
    supervisor: libc::pid_t,
    already_gone: bool,
}

#[cfg(target_os = "macos")]
impl SupervisorWatch {
    fn new(supervisor: libc::pid_t) -> Option<Self> {
        // SAFETY: one change, no events read; the structs are valid for the call.
        unsafe {
            let queue = libc::kqueue();
            if queue < 0 {
                return None;
            }
            let change = libc::kevent {
                ident: supervisor as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD,
                fflags: libc::NOTE_EXIT,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let failed = libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null());
            let already_gone = failed < 0 && *libc::__error() == libc::ESRCH;
            (failed >= 0 || already_gone).then_some(Self {
                queue,
                already_gone,
            })
        }
    }

    fn gone_within(&self, millis: libc::c_int) -> bool {
        if self.already_gone {
            return true;
        }
        let wait = libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::c_long::from(millis) * 1_000_000,
        };
        // SAFETY: room for one event, as counted.
        unsafe {
            let mut out: libc::kevent = std::mem::zeroed();
            libc::kevent(self.queue, std::ptr::null(), 0, &mut out, 1, &wait) > 0
        }
    }
}

#[cfg(target_os = "linux")]
impl SupervisorWatch {
    fn new(supervisor: libc::pid_t) -> Option<Self> {
        // SAFETY: pidfd_open takes two integers.
        let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, supervisor, 0) } as RawFd;
        // SAFETY: reading this thread's errno.
        let error = if pidfd < 0 {
            unsafe { *libc::__errno_location() }
        } else {
            0
        };
        matches!(error, 0 | libc::ESRCH | libc::ENOSYS).then_some(Self {
            pidfd,
            supervisor,
            already_gone: error == libc::ESRCH,
        })
    }

    fn gone_within(&self, millis: libc::c_int) -> bool {
        if self.already_gone {
            return true;
        }
        if self.pidfd < 0 {
            // Linux older than 5.3: sleep, then look.
            let wait = libc::timespec {
                tv_sec: 0,
                tv_nsec: libc::c_long::from(millis) * 1_000_000,
            };
            // SAFETY: a valid timespec; signal 0 only probes.
            return unsafe {
                libc::nanosleep(&wait, std::ptr::null_mut());
                libc::kill(self.supervisor, 0) != 0 && *libc::__errno_location() == libc::ESRCH
            };
        }
        let mut entry = libc::pollfd {
            fd: self.pidfd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, as counted.
        unsafe { libc::poll(&mut entry, 1, millis) > 0 && entry.revents != 0 }
    }
}
