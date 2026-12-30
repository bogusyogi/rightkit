use std::{
    io,
    os::fd::RawFd,
    sync::atomic::{AtomicI32, Ordering},
};

/// The descriptor policy of a spawned child (Orthic-Labs/rightkit#835): every descriptor above
/// stderr is marked close-on-exec between `fork` and `exec`, except the listed ones, whose
/// close-on-exec flag is cleared so they survive. Descriptors 0, 1 and 2 are never touched:
/// they are the child's stdio, which the spawning `Command` has already wired by the time a
/// `pre_exec` hook runs.
///
/// Everything that allocates, reads a directory or can fail for a reason the caller could act
/// on happens in the constructors, in the parent. [`apply`](Self::apply) is the only part that
/// runs in the forked child.
pub(crate) struct Inheritance {
    allowed: Vec<RawFd>,
    upper_bound: RawFd,
    /// Also honour [`SHARED_BOUND`] (the `SanitizeDescriptors` path, whose registration-time
    /// snapshot can be stale by the time the caller spawns).
    shared: bool,
    validation_error: Option<i32>,
}

/// Descriptors above the highest listed one that the child loop still visits (std's exec-error
/// pipe and descriptors opened between the listing and the fork land just above it).
const SWEEP_MARGIN: RawFd = 256;
/// Safety net for the child loop when the parent cannot list its descriptors.
const FALLBACK_CAP: RawFd = 65_536;

/// Sweep bound last refreshed in the parent by `refresh_shared_bound` (called when a sanitizing
/// hook is registered and by `SanitizeDescriptors::refresh_sanitized`). The hook reads it in
/// the child with one atomic load, which is async-signal-safe.
static SHARED_BOUND: AtomicI32 = AtomicI32::new(0);

/// Re-lists the parent's descriptors and publishes the bound; a failed listing leaves it.
pub(crate) fn refresh_shared_bound() {
    if let Some(highest) = highest_open_descriptor() {
        SHARED_BOUND.store(
            highest.saturating_add(SWEEP_MARGIN).saturating_add(1),
            Ordering::Relaxed,
        );
    }
}

/// Highest descriptor open in this process, from `/proc/self/fd` or `/dev/fd`; `None` when
/// neither can be listed. Runs in the parent only (it allocates).
fn highest_open_descriptor() -> Option<RawFd> {
    ["/proc/self/fd", "/dev/fd"].into_iter().find_map(|path| {
        std::fs::read_dir(path).ok().map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().to_str()?.parse::<RawFd>().ok())
                .max()
                .unwrap_or(2)
        })
    })
}

impl Inheritance {
    /// Validating constructor for the `OwnedCommand` path: a listed descriptor that is not open
    /// fails the spawn before anything starts (`EBADF`).
    pub(crate) fn new(allowed: Vec<RawFd>) -> io::Result<Self> {
        let this = Self::build(allowed, false);
        if let Some(code) = this.validation_error {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok(this)
    }

    /// Constructor for builders that cannot return an error (`SanitizeDescriptors`): a listed
    /// descriptor that is not open (or negative) is recorded in the parent and reported by
    /// the child. Checking before spawn prevents std's newly opened exec-error pipe from
    /// accidentally occupying an invalid keep-list descriptor and becoming inheritable.
    pub(crate) fn unchecked(allowed: Vec<RawFd>) -> Self {
        refresh_shared_bound();
        Self::build(allowed, true)
    }

    fn build(mut allowed: Vec<RawFd>, shared: bool) -> Self {
        allowed.sort_unstable();
        allowed.dedup();
        let validation_error = allowed.iter().find_map(|&fd| {
            if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
                Some(
                    io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EBADF),
                )
            } else {
                None
            }
        });
        // The bound is the highest descriptor open in the parent right now plus a small margin,
        // never `_SC_OPEN_MAX`: with a large RLIMIT_NOFILE a limit-sized loop costs hundreds of
        // thousands of `fcntl` calls per spawn in the forked child. Only when no listing works
        // does the loop fall back to the descriptor limit, capped at `FALLBACK_CAP`.
        // Race: a descriptor another thread opens between this listing and the fork, above the
        // bound, is not swept (the same window exists for any listing-based sweep).
        let upper_bound = match highest_open_descriptor() {
            Some(highest) => highest.saturating_add(SWEEP_MARGIN).saturating_add(1),
            None => {
                let maximum = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
                let maximum = if maximum < 0 { 4096 } else { maximum };
                maximum.min(FALLBACK_CAP as libc::c_long) as RawFd
            }
        };
        Self {
            allowed,
            upper_bound,
            shared,
            validation_error,
        }
    }

    /// Runs in the forked child, between `fork` and `exec`.
    ///
    /// Async-signal-safety invariant (code review, not a runtime check): this function and
    /// [`exclude`](Self::exclude) call only `fcntl` and `syscall(SYS_close_range)`, read
    /// `self.allowed` and `self.upper_bound` (plain integers and a `Vec` that is only
    /// iterated), and build `io::Error` values from an errno, which stores the code in the
    /// error itself and allocates nothing. No allocation, no lock, no directory traversal, no
    /// destructor with side effects, no use of `std::env` or any other global state.
    pub(crate) fn apply(&self) -> io::Result<()> {
        if let Some(code) = self.validation_error {
            return Err(io::Error::from_raw_os_error(code));
        }
        let mut first = 3u32;
        for &fd in self.allowed.iter().filter(|fd| **fd >= 3) {
            self.exclude(first, fd as u32 - 1)?;
            first = fd as u32 + 1;
        }
        self.exclude(first, u32::MAX)?;
        for &fd in self.allowed.iter().filter(|fd| **fd >= 3) {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Marks every open descriptor in `first..=last` close-on-exec. Never closes one: a
    /// descriptor that is already close-on-exec (std's exec-error pipe among them) must stay
    /// open until `exec`, or a failed exec would look like a successful spawn.
    fn exclude(&self, first: u32, last: u32) -> io::Result<()> {
        if first > last {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            // CLOSE_RANGE_CLOEXEC (Linux 5.11) marks the whole range in one call. A kernel or
            // seccomp policy that refuses it (ENOSYS, EINVAL, EPERM) falls through to the loop.
            const CLOSE_RANGE_CLOEXEC: libc::c_uint = 4;
            if unsafe { libc::syscall(libc::SYS_close_range, first, last, CLOSE_RANGE_CLOEXEC) }
                == 0
            {
                return Ok(());
            }
        }
        let bound = if self.shared {
            self.upper_bound.max(SHARED_BOUND.load(Ordering::Relaxed))
        } else {
            self.upper_bound
        };
        let end = last.min(bound.saturating_sub(1) as u32);
        for fd in first..=end {
            let fd = fd as RawFd;
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::EBADF) {
                    return Err(error);
                }
            } else if flags & libc::FD_CLOEXEC == 0
                && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// Raises the child's nice value to at least `floor`, between `fork` and `exec`. It only ever
/// lowers priority, which an unprivileged process may do: a value already at or above `floor`
/// is left alone. Async-signal-safe: `getpriority` and `setpriority` only, no allocation.
pub(crate) fn raise_nice_to(floor: libc::c_int) -> io::Result<()> {
    // SAFETY: getpriority takes no pointers. On error it returns -1, which is a valid nice
    // value below any floor used here, so the raise below still runs and is always permitted.
    let current = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    if current >= floor {
        return Ok(());
    }
    // SAFETY: setpriority takes no pointers; `0` names the calling process.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, floor) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// macOS: request the utility quality of service for the calling thread, which becomes the
/// child's initial thread across exec. Advisory: a refusal is ignored. Called between fork and
/// exec; it is a thin kernel call with no allocation.
#[cfg(target_os = "macos")]
pub(crate) fn set_utility_qos() {
    // SAFETY: takes a class value and a relative priority only.
    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
}

/// How long the parent-death watchdog waits for the child to leave after `SIGTERM` before `SIGKILL`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) const WATCHDOG_GRACE_STEPS: u32 = 40; // 40 steps of 50 ms: 2 s
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) const WATCHDOG_STEP_NANOS: libc::c_long = 50_000_000;
/// How long the spawning side waits for the watchdog to report that it is armed.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const WATCHDOG_ARM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Parent-death tie for the child's whole process group (macOS and Linux). macOS has no
/// `PR_SET_PDEATHSIG`, and on Linux that signal reaches the direct child only (a shell's forked
/// command, or anything the child started, would outlive the supervisor), so a small watchdog process is
/// started for `child` (a direct, unreaped child of this process that leads its own process
/// group). The watchdog is forked twice (the middle process exits at once and is reaped here,
/// so the watchdog is re-parented to launchd and never becomes a zombie of this process), calls
/// `setsid`, closes every inherited descriptor but its report pipe, and then blocks in a kqueue
/// holding two `EVFILT_PROC | NOTE_EXIT` knotes (macOS), or polling two pidfds (Linux), one on
/// this process (the supervisor), one on the child. It acts as follows:
///
/// - the child exits first: the watchdog waits 200 ms for the supervisor's exit; if none arrives
///   the child left on its own, the watchdog exits and nothing is signalled, so members the child
///   left running stay, also when the supervisor dies later;
/// - the supervisor exits first (including `SIGKILL`, with no cleanup): `SIGTERM` goes to the
///   child's process group, and `SIGKILL` two seconds later if any member is still there (the
///   child itself may already be gone), then the watchdog exits.
///
/// This function returns only after the watchdog reported that both knotes are registered
/// (the report pipe), while the child is still this process's unreaped child, so its pid cannot
/// have been recycled when it was registered. A child that already exited when the knote was
/// registered (`ESRCH`) counts as armed and is treated as a child that exited first. On any
/// failure the caller must stop the child: it has no tie.
///
/// A `child` of 0 or 1, or this process's own group, is refused: its negation would signal
/// processes that are not the child's.
///
/// Only async-signal-safe calls run in the forked processes (`fork`, `setsid`, `open`, `dup2`,
/// `close`, `kqueue`, `kevent` or `pidfd_open` and `poll`, `kill`, `nanosleep`, `write`,
/// `_exit`); nothing allocates there. On Linux older than 5.3 (`pidfd_open` gives `ENOSYS`)
/// the watchdog polls `kill(pid, 0)` every 50 ms instead, which reads a recycled pid as alive.
///
/// Residual windows, documented in the changelog: the child runs untied between its spawn and
/// the moment this returns; and the watchdog's final `kill` names a pid after the supervisor
/// died, so a child that exits and whose number is recycled inside that gap (microseconds, and
/// the number space must wrap) could be mistaken for the child (the user-space gap
/// [`crate::identity`] describes).
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn arm_parent_death_watch(child: u32) -> io::Result<()> {
    // SAFETY: getpid has no preconditions.
    let supervisor = unsafe { libc::getpid() };
    let child = child as libc::pid_t;
    // SAFETY: getpgrp has no preconditions.
    if child <= 1 || child == unsafe { libc::getpgrp() } {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    // Listed before the fork (allocation is not allowed after it) so the watchdog can close
    // every descriptor it inherited: holding another child's pipe end would stop its reader
    // from ever seeing EOF.
    let inherited = open_descriptors();
    fork_watchdog(|ack_read, ack_write| {
        run_watchdog(
            supervisor,
            child,
            #[cfg(target_os = "linux")]
            -1,
            ack_read,
            ack_write,
            &inherited,
        )
    })
}

/// A child that is tied once it has run for a while. The descriptor stands for the child itself, so
/// a number given to another process in the meantime cannot be mistaken for it.
#[cfg(target_os = "linux")]
struct LaterTie {
    child: libc::pid_t,
    child_fd: std::os::fd::OwnedFd,
    due: std::time::Instant,
}

/// Arms the watch of [`arm_parent_death_watch`] when `child` still runs after `delay`. Forking this
/// process costs two copies of its page tables and a fault for every page written after it, more
/// than a short command itself; most commands are done before the watch would start. A child that
/// then cannot be tied is stopped with its group. `child` must be an unreaped child of this process
/// that leads its own group. Kernels without `pidfd_open` are armed at once.
#[cfg(target_os = "linux")]
pub(crate) fn arm_parent_death_watch_after(
    child: u32,
    delay: std::time::Duration,
) -> io::Result<()> {
    use std::os::fd::FromRawFd;
    use std::sync::{mpsc, OnceLock};
    static LATER: OnceLock<Option<mpsc::Sender<LaterTie>>> = OnceLock::new();
    let pid = child as libc::pid_t;
    // SAFETY: getpgrp has no preconditions.
    if pid <= 1 || pid == unsafe { libc::getpgrp() } {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    // SAFETY: pidfd_open takes no pointers; the child is unreaped, so the number is its own.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as RawFd;
    if fd < 0 {
        return arm_parent_death_watch(child);
    }
    let tie = LaterTie {
        child: pid,
        // SAFETY: a descriptor opened just above and owned by nobody else.
        child_fd: unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) },
        due: std::time::Instant::now() + delay,
    };
    let sender = LATER.get_or_init(|| {
        let (sender, ties) = mpsc::channel::<LaterTie>();
        std::thread::Builder::new()
            .name("tie-later".into())
            .spawn(move || {
                // Every caller waits equally long, so the ties fall due in the order they came.
                while let Ok(tie) = ties.recv() {
                    std::thread::sleep(
                        tie.due.saturating_duration_since(std::time::Instant::now()),
                    );
                    tie_if_running(&tie);
                }
            })
            .ok()?;
        Some(sender)
    });
    match sender.as_ref().map(|sender| sender.send(tie)) {
        Some(Ok(())) => Ok(()),
        _ => arm_parent_death_watch(child),
    }
}

#[cfg(target_os = "linux")]
fn tie_if_running(tie: &LaterTie) {
    use std::os::fd::AsRawFd;
    let child_fd = tie.child_fd.as_raw_fd();
    let running = || {
        let mut entry = libc::pollfd {
            fd: child_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, as counted; a zero timeout never waits.
        unsafe { libc::poll(&mut entry, 1, 0) == 0 }
    };
    if !running() {
        return;
    }
    // SAFETY: getpid has no preconditions.
    let supervisor = unsafe { libc::getpid() };
    let mut inherited = open_descriptors();
    inherited.retain(|fd| *fd != child_fd);
    let armed = fork_watchdog(|ack_read, ack_write| {
        run_watchdog(
            supervisor, tie.child, child_fd, ack_read, ack_write, &inherited,
        )
    });
    if armed.is_err() && running() {
        // SAFETY: the child runs, so the number is still its own, and it leads this group.
        unsafe { libc::kill(-tie.child, libc::SIGKILL) };
    }
}

/// Forks a watchdog, re-parented away from this process, that runs `run(ack_read, ack_write)`,
/// and waits until it reports that it is armed. `run` must not allocate and must not return.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn fork_watchdog(run: impl FnOnce(RawFd, RawFd)) -> io::Result<()> {
    let mut ends = [0 as libc::c_int; 2];
    // SAFETY: `ends` holds the two descriptors pipe(2) writes.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let [ack_read, ack_write] = ends;
    for fd in ends {
        // SAFETY: fcntl on descriptors created just above.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
    // SAFETY: the forked processes only make the async-signal-safe calls listed above.
    let middle = unsafe { libc::fork() };
    if middle < 0 {
        let error = io::Error::last_os_error();
        // SAFETY: closing the two descriptors created above.
        unsafe {
            libc::close(ack_read);
            libc::close(ack_write);
        }
        return Err(error);
    }
    if middle == 0 {
        // SAFETY: as above; the middle process only forks and exits.
        let watchdog = unsafe { libc::fork() };
        if watchdog == 0 {
            run(ack_read, ack_write);
            // SAFETY: `run` never returns; this only keeps a mistake from running on.
            unsafe { libc::_exit(1) };
        }
        // SAFETY: _exit is async-signal-safe and runs no destructors.
        unsafe { libc::_exit(if watchdog < 0 { 1 } else { 0 }) }
    }
    // SAFETY: closing this process's copy of the write end; the watchdog has its own.
    unsafe { libc::close(ack_write) };
    let mut status: libc::c_int = 0;
    let reaped = loop {
        // SAFETY: `middle` is a child this function just forked and nothing else reaps.
        let result = unsafe { libc::waitpid(middle, &mut status, 0) };
        if result >= 0 {
            break true;
        }
        match io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => continue,
            // Collected elsewhere (a foreign waitpid(-1)): the report pipe still decides.
            _ => break false,
        }
    };
    let middle_ok = !reaped || (libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    let armed = middle_ok && read_ack(ack_read);
    // SAFETY: closing the read end created above.
    unsafe { libc::close(ack_read) };
    if armed {
        Ok(())
    } else {
        Err(io::Error::other(
            "the parent-death watchdog could not be armed",
        ))
    }
}

/// True when the watchdog wrote its `A` (armed) byte within [`WATCHDOG_ARM_TIMEOUT`].
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn read_ack(fd: libc::c_int) -> bool {
    let deadline = std::time::Instant::now() + WATCHDOG_ARM_TIMEOUT;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        let mut entry = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = left.as_millis().min(libc::c_int::MAX as u128) as libc::c_int;
        // SAFETY: one valid pollfd, as counted.
        let ready = unsafe { libc::poll(&mut entry, 1, millis.max(1)) };
        if ready < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return false;
        }
        if ready == 0 {
            continue; // re-check the deadline
        }
        let mut byte = 0u8;
        // SAFETY: reading one byte into a local.
        let count = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
        return count == 1 && byte == b'A';
    }
}

/// The descriptors this process has open, for the watchdog to close, and every free number
/// between and just above them: another thread may open one of those before the fork.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn open_descriptors() -> Vec<RawFd> {
    let listed: Option<Vec<RawFd>> = std::fs::read_dir("/dev/fd").ok().map(|entries| {
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_str()?.parse::<RawFd>().ok())
            .collect()
    });
    let Some(mut open) = listed else {
        // SAFETY: getdtablesize has no preconditions.
        let limit = unsafe { libc::getdtablesize() }.clamp(3, 65_536);
        return (3..limit).collect();
    };
    // A new descriptor gets the lowest free number.
    let top = open.iter().copied().max().unwrap_or(2).min(65_536) + 256;
    open.retain(|&fd| fd >= top);
    open.extend(3..top);
    open
}

#[cfg(target_os = "macos")]
fn proc_exit_change(pid: libc::pid_t, tag: usize) -> libc::kevent {
    libc::kevent {
        ident: pid as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_RECEIPT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: tag as *mut libc::c_void,
    }
}

/// The watchdog process body. Never returns and never allocates. See
/// [`arm_parent_death_watch`].
#[cfg(target_os = "macos")]
fn run_watchdog(
    supervisor: libc::pid_t,
    child: libc::pid_t,
    ack_read: libc::c_int,
    ack_write: libc::c_int,
    inherited: &[RawFd],
) -> ! {
    const PARENT_TAG: usize = 1;
    const CHILD_TAG: usize = 2;
    // SAFETY: only async-signal-safe libc calls, on descriptors and values owned by this
    // process; every path ends in `_exit`.
    unsafe {
        let report = |byte: u8| {
            libc::write(ack_write, (&byte as *const u8).cast(), 1);
            libc::close(ack_write);
        };
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::setsid();
        libc::close(ack_read);
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        if null >= 0 {
            for target in 0..3 {
                libc::dup2(null, target);
            }
            if null > 2 {
                libc::close(null);
            }
        }
        for &fd in inherited {
            if fd > 2 && fd != ack_write {
                libc::close(fd);
            }
        }
        let kq = libc::kqueue();
        if kq < 0 {
            report(b'F');
            libc::_exit(1);
        }
        let changes = [
            proc_exit_change(supervisor, PARENT_TAG),
            proc_exit_change(child, CHILD_TAG),
        ];
        let mut receipts: [libc::kevent; 2] = std::mem::zeroed();
        let no_wait = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let count = libc::kevent(kq, changes.as_ptr(), 2, receipts.as_mut_ptr(), 2, &no_wait);
        if count != 2 {
            report(b'F');
            libc::_exit(1);
        }
        let (mut parent_error, mut child_error) = (-1, -1);
        for receipt in &receipts {
            let error = if receipt.flags & libc::EV_ERROR != 0 {
                receipt.data as i32
            } else {
                0
            };
            match receipt.udata as usize {
                PARENT_TAG => parent_error = error,
                CHILD_TAG => child_error = error,
                _ => {}
            }
        }
        // `ESRCH` for the child: it already exited (XNU hides an exiting process from
        // registration). What it started may still run, so this is a child that left first.
        if (child_error != 0 && child_error != libc::ESRCH)
            || (parent_error != 0 && parent_error != libc::ESRCH)
        {
            report(b'F');
            libc::_exit(1);
        }
        report(b'A');
        // `ESRCH` for the supervisor: it died before registration, so act at once.
        let mut parent_dead = parent_error == libc::ESRCH;
        let mut child_left = child_error == libc::ESRCH;
        // A child exit can be reported a moment before the supervisor's (a child that reads the
        // supervisor's pipe sees EOF first): as on Linux, give the supervisor a short window
        // before deciding the child left on its own.
        let window = libc::timespec {
            tv_sec: 0,
            tv_nsec: 200_000_000,
        };
        let mut out: [libc::kevent; 2] = std::mem::zeroed();
        while !parent_dead {
            let timeout: *const libc::timespec = if child_left {
                &window
            } else {
                std::ptr::null()
            };
            let count = libc::kevent(kq, std::ptr::null(), 0, out.as_mut_ptr(), 2, timeout);
            if count < 0 {
                if *libc::__error() == libc::EINTR {
                    continue;
                }
                libc::_exit(1);
            }
            let events = &out[..count as usize];
            if events.iter().any(|e| e.ident == supervisor as usize) {
                parent_dead = true;
            } else if count == 0 {
                // The window passed: the child left on its own. What it left in the group keeps
                // the supervisor watched, looking again each window, until the group is empty.
                if libc::kill(-child, 0) != 0 {
                    libc::_exit(0);
                }
            } else if events.iter().any(|e| e.ident == child as usize) {
                child_left = true;
            }
        }
        // The child leads its own group (setpgid/setsid before exec), so -child is its group.
        // The child itself is no guide from here: it may leave while what it started stays, so
        // only an empty group ends the wait (as on Linux).
        if libc::kill(-child, libc::SIGTERM) != 0 {
            libc::_exit(0);
        }
        let step = libc::timespec {
            tv_sec: 0,
            tv_nsec: WATCHDOG_STEP_NANOS,
        };
        for _ in 0..WATCHDOG_GRACE_STEPS {
            if libc::kill(-child, 0) != 0 {
                libc::_exit(0);
            }
            libc::nanosleep(&step, std::ptr::null_mut());
        }
        libc::kill(-child, libc::SIGKILL);
        libc::_exit(0);
    }
}

/// Linux watchdog body: the macOS one with pidfds in place of kqueue knotes. `child_fd` is the
/// child's pidfd, or -1 to open one here. Never returns and never allocates. See [`arm_parent_death_watch`].
#[cfg(target_os = "linux")]
fn run_watchdog(
    supervisor: libc::pid_t,
    child: libc::pid_t,
    child_fd: RawFd,
    ack_read: libc::c_int,
    ack_write: libc::c_int,
    inherited: &[RawFd],
) -> ! {
    // SAFETY: only async-signal-safe libc calls and raw syscalls, on descriptors and values
    // owned by this process; every path ends in `_exit`.
    unsafe {
        let report = |byte: u8| {
            libc::write(ack_write, (&byte as *const u8).cast(), 1);
            libc::close(ack_write);
        };
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::setsid();
        libc::close(ack_read);
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        if null >= 0 {
            for target in 0..3 {
                libc::dup2(null, target);
            }
            if null > 2 {
                libc::close(null);
            }
        }
        for &fd in inherited {
            if fd > 2 && fd != ack_write {
                libc::close(fd);
            }
        }
        let errno = || *libc::__errno_location();
        // Without a descriptor from the supervisor, the child is still its unreaped child here (it
        // waits for the ack), so its number cannot have been recycled.
        let child_fd = if child_fd >= 0 {
            child_fd
        } else {
            libc::syscall(libc::SYS_pidfd_open, child, 0) as libc::c_int
        };
        let child_open_error = if child_fd < 0 { errno() } else { 0 };
        let parent_fd = libc::syscall(libc::SYS_pidfd_open, supervisor, 0) as libc::c_int;
        let parent_open_error = if parent_fd < 0 { errno() } else { 0 };
        let polling = child_open_error == libc::ENOSYS || parent_open_error == libc::ENOSYS;
        if !polling {
            if child_open_error == libc::ESRCH {
                report(b'A'); // already gone: nothing to tie
                libc::_exit(0);
            }
            if child_open_error != 0 || (parent_open_error != 0 && parent_open_error != libc::ESRCH)
            {
                report(b'F');
                libc::_exit(1);
            }
        }
        report(b'A');
        let step = libc::timespec {
            tv_sec: 0,
            tv_nsec: WATCHDOG_STEP_NANOS,
        };
        // Whether `fd` (or, when polling, `pid`) has exited, waiting at most `millis`.
        let gone = |fd: libc::c_int, pid: libc::pid_t, millis: libc::c_int| -> bool {
            if polling || fd < 0 {
                if libc::kill(pid, 0) != 0 && errno() == libc::ESRCH {
                    return true;
                }
                if millis != 0 {
                    libc::nanosleep(&step, std::ptr::null_mut());
                }
                return false;
            }
            let mut entry = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            libc::poll(&mut entry, 1, millis) > 0 && entry.revents != 0
        };
        // `ESRCH` for the supervisor: it died before the watch began, so act at once.
        let mut parent_dead = !polling && parent_open_error == libc::ESRCH;
        let mut child_left = false;
        while !parent_dead {
            if polling {
                parent_dead = gone(-1, supervisor, 0);
                if !parent_dead && (child_left || gone(-1, child, 0)) {
                    // Same window as below: a child killed by the death signal goes with the
                    // supervisor.
                    libc::nanosleep(
                        &libc::timespec {
                            tv_sec: 0,
                            tv_nsec: 200_000_000,
                        },
                        std::ptr::null_mut(),
                    );
                    if gone(-1, supervisor, 0) {
                        parent_dead = true;
                    } else if libc::kill(-child, 0) != 0 {
                        libc::_exit(0);
                    } else {
                        child_left = true;
                    }
                } else if !parent_dead {
                    libc::nanosleep(&step, std::ptr::null_mut());
                }
                continue;
            }
            let mut entries = [
                libc::pollfd {
                    fd: parent_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: child_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // Once the child has left, the supervisor alone is polled, a window at a time.
            let (watched, millis) = if child_left { (1, 200) } else { (2, -1) };
            let ready = libc::poll(entries.as_mut_ptr(), watched, millis);
            if ready < 0 {
                if errno() == libc::EINTR {
                    continue;
                }
                libc::_exit(1);
            }
            if entries[0].revents != 0 {
                parent_dead = true;
            } else if child_left {
                // What the child left in its group keeps the supervisor watched until the group
                // is empty.
                if libc::kill(-child, 0) != 0 {
                    libc::_exit(0);
                }
            } else if entries[1].revents != 0 {
                // The direct child's death signal fires with the supervisor's exit, so a child
                // exit can be reported a moment before the supervisor's: the next look gives the
                // supervisor a window before deciding the child left on its own.
                child_left = true;
            }
        }
        // The child itself is no guide here: the direct child's death signal fires
        // with the supervisor's exit, so the child is usually already gone while what it started
        // is not. The child leads its own group (setpgid/setsid before exec), so -child is its
        // group, and a group id is not handed out again while any member lives: signalling -child
        // reaches only what is left of that group (ESRCH when nothing is).
        if libc::kill(-child, libc::SIGTERM) != 0 {
            libc::_exit(0);
        }
        for _ in 0..WATCHDOG_GRACE_STEPS {
            if libc::kill(-child, 0) != 0 {
                libc::_exit(0);
            }
            libc::nanosleep(&step, std::ptr::null_mut());
        }
        libc::kill(-child, libc::SIGKILL);
        libc::_exit(0);
    }
}

/// Linux: `PR_SET_PDEATHSIG(SIGTERM)` on the direct child, called in the new process between
/// `fork` and `exec` (async-signal-safe: `prctl` and `getppid` only). It is the first line of
/// the tie; [`arm_parent_death_watch`] adds the group-wide one. The kernel fires it when the
/// thread that forked the child exits, and it targets only that child:
///
/// - it signals the direct child only, never the rest of its process group (the watchdog
///   covers the group);
/// - it is a catchable `SIGTERM`, so a child that ignores or handles it can keep running, and
///   there is no `SIGKILL` escalation;
/// - the kernel keys it to the forking *thread*, so a supervisor that spawns from a short-lived
///   thread terminates its children when that thread ends.
///
/// `supervisor` is the pid of the process that spawned the child.
#[cfg(target_os = "linux")]
pub(crate) fn die_with_parent(supervisor: libc::pid_t) -> io::Result<()> {
    // SAFETY: PR_SET_PDEATHSIG takes a signal number and no pointers.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // The supervisor may have died between fork and prctl. The death signal would then never
    // arrive, so fail the spawn rather than run untied.
    // SAFETY: getppid has no preconditions.
    if unsafe { libc::getppid() } != supervisor {
        return Err(io::Error::from_raw_os_error(libc::ESRCH));
    }
    Ok(())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod open_descriptors_tests {
    use std::os::fd::AsRawFd;

    #[test]
    fn a_descriptor_opened_after_the_list_is_closed_too() {
        let listed = super::open_descriptors();
        let later: Vec<_> = (0..16)
            .map(|_| std::fs::File::open("/dev/null").expect("open"))
            .collect();
        for file in &later {
            assert!(listed.contains(&file.as_raw_fd()));
        }
    }
}
