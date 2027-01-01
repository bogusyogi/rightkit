use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, Ordering};
use std::time::Duration;

const COUNT: usize = 32;

static BYTES: [AtomicI64; COUNT] = [const { AtomicI64::new(0) }; COUNT];
static BLOCKS: [AtomicI64; COUNT] = [const { AtomicI64::new(0) }; COUNT];

thread_local! {
    static TAG: Cell<u8> = const { Cell::new(0) };
}

fn swap(tag: u8) -> u8 {
    TAG.try_with(|current| current.replace(tag)).unwrap_or(0)
}

pub fn tag(tag: u8) {
    swap(tag);
}

pub struct Scope(u8);

impl Drop for Scope {
    fn drop(&mut self) {
        swap(self.0);
    }
}

pub fn enter(tag: u8) -> Scope {
    Scope(swap(tag))
}

pub fn usage() -> Option<Vec<(u8, u64, u64)>> {
    let read: Vec<(u8, u64, u64)> = (0u8..)
        .zip(BYTES.iter().zip(BLOCKS.iter()))
        .map(|(tag, (bytes, blocks))| {
            (
                tag,
                u64::try_from(bytes.load(Ordering::Relaxed)).unwrap_or(0),
                u64::try_from(blocks.load(Ordering::Relaxed)).unwrap_or(0),
            )
        })
        .collect();
    read.iter()
        .any(|(_, _, blocks)| *blocks > 0)
        .then_some(read)
}

fn account(tag: u8, bytes: i64, blocks: i64) {
    let index = usize::from(tag);
    if let (Some(held), Some(count)) = (BYTES.get(index), BLOCKS.get(index)) {
        held.fetch_add(bytes, Ordering::Relaxed);
        count.fetch_add(blocks, Ordering::Relaxed);
    }
}

const HEADER: usize = 8;

fn header(layout: Layout) -> usize {
    layout.align().max(HEADER)
}

fn widened(size: usize, layout: Layout) -> Option<Layout> {
    Layout::from_size_align(size.checked_add(header(layout))?, layout.align()).ok()
}

unsafe fn stamp(base: *mut u8, layout: Layout) -> *mut u8 {
    if base.is_null() {
        return base;
    }
    let tag = TAG.try_with(Cell::get).unwrap_or(0);
    // SAFETY: the block holds `header` bytes before the caller's part, and `header >= 1`.
    let user = unsafe {
        let user = base.add(header(layout));
        user.sub(1).write(tag);
        user
    };
    account(tag, layout.size() as i64, 1);
    user
}

pub struct TaggedHeap;

// SAFETY: every block is a System block widened by a header that is a multiple of the requested
// alignment, so the returned pointer keeps that alignment; the same header size is recomputed from
// the same layout on release.
unsafe impl GlobalAlloc for TaggedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(outer) = widened(layout.size(), layout) else {
            return std::ptr::null_mut();
        };
        // SAFETY: `outer` is larger than zero.
        unsafe { stamp(System.alloc(outer), layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let Some(outer) = widened(layout.size(), layout) else {
            return std::ptr::null_mut();
        };
        // SAFETY: `outer` is larger than zero.
        unsafe { stamp(System.alloc_zeroed(outer), layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some(outer) = widened(layout.size(), layout) else {
            return;
        };
        // SAFETY: `ptr` came from this allocator with `layout`, so the tag byte and the block
        // start sit `1` and `header` bytes before it.
        unsafe {
            account(ptr.sub(1).read(), -(layout.size() as i64), -1);
            System.dealloc(ptr.sub(header(layout)), outer);
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let (Some(old), Some(new)) = (widened(layout.size(), layout), widened(new_size, layout))
        else {
            return std::ptr::null_mut();
        };
        // SAFETY: as in `dealloc`; System keeps the header bytes when it moves the block.
        unsafe {
            let base = System.realloc(ptr.sub(header(layout)), old, new.size());
            if base.is_null() {
                return base;
            }
            let user = base.add(header(layout));
            account(
                user.sub(1).read(),
                new_size as i64 - layout.size() as i64,
                0,
            );
            user
        }
    }
}

const UNDECIDED: u8 = 0;
const TAGGED: u8 = 1;
const PLAIN: u8 = 2;

static MODE: AtomicU8 = AtomicU8::new(UNDECIDED);

/// Whether a switch value turns a default-on behaviour off: `0` or `off`.
pub fn switched_off(value: Option<&[u8]>) -> bool {
    matches!(value, Some(b"0" | b"off"))
}

/// Whether a switch value turns a default-off behaviour on: `1` or `on`.
pub fn switched_on(value: Option<&[u8]>) -> bool {
    matches!(value, Some(b"1" | b"on"))
}

/// Reads an environment variable into `buffer` without allocating, so an allocator may call it.
#[cfg(unix)]
fn environment<'a>(name: &CStr, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    // SAFETY: `name` ends in NUL; the result is null or a NUL-ended string, copied at once.
    let value = unsafe {
        let found = libc::getenv(name.as_ptr());
        if found.is_null() {
            return None;
        }
        CStr::from_ptr(found).to_bytes()
    };
    let held = buffer.get_mut(..value.len())?;
    held.copy_from_slice(value);
    Some(held)
}

#[cfg(windows)]
fn environment<'a>(name: &CStr, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn GetEnvironmentVariableA(name: *const u8, buffer: *mut u8, size: u32) -> u32;
    }

    let size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `name` ends in NUL and `buffer` holds `size` bytes.
    let length =
        unsafe { GetEnvironmentVariableA(name.as_ptr().cast(), buffer.as_mut_ptr(), size) };
    let length = usize::try_from(length).ok()?;
    (length > 0).then(|| buffer.get(..length)).flatten()
}

#[cfg(not(any(unix, windows)))]
fn environment<'a>(_name: &CStr, _buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    None
}

/// Whether blocks are tagged in this process. False only after a [`SwitchedHeap`] read its switch
/// as off; then [`usage`] has nothing to report.
pub fn tagging() -> bool {
    MODE.load(Ordering::Acquire) != PLAIN
}

/// [`TaggedHeap`] with an opt-out: the named environment variable set to `off` makes every block a
/// plain System block. It is read once, at the first allocation, and never changes afterwards.
pub struct SwitchedHeap(pub &'static CStr);

impl SwitchedHeap {
    fn plain(&self) -> bool {
        let mode = MODE.load(Ordering::Acquire);
        if mode != UNDECIDED {
            return mode == PLAIN;
        }
        let mut buffer = [0u8; 8];
        let read = if switched_off(environment(self.0, &mut buffer)) {
            PLAIN
        } else {
            TAGGED
        };
        match MODE.compare_exchange(UNDECIDED, read, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => read == PLAIN,
            Err(first) => first == PLAIN,
        }
    }
}

// SAFETY: the choice between System and TaggedHeap is made before the first block exists and never
// changes, so a block is always released by the side that made it.
unsafe impl GlobalAlloc for SwitchedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is passed on unchanged.
        unsafe {
            if self.plain() {
                System.alloc(layout)
            } else {
                TaggedHeap.alloc(layout)
            }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is passed on unchanged.
        unsafe {
            if self.plain() {
                System.alloc_zeroed(layout)
            } else {
                TaggedHeap.alloc_zeroed(layout)
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract is passed on unchanged.
        unsafe {
            if self.plain() {
                System.dealloc(ptr, layout)
            } else {
                TaggedHeap.dealloc(ptr, layout)
            }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's contract is passed on unchanged.
        unsafe {
            if self.plain() {
                System.realloc(ptr, layout, new_size)
            } else {
                TaggedHeap.realloc(ptr, layout, new_size)
            }
        }
    }
}

static RECLAIMING: AtomicBool = AtomicBool::new(false);
static RECLAIMS: AtomicU64 = AtomicU64::new(0);

/// Asks the platform allocator to give freed pages back. False where there is no such call.
#[cfg(target_os = "macos")]
pub fn reclaim() -> bool {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }

    // SAFETY: a null zone means every zone and a zero goal means all that can be released.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    true
}

/// Asks the platform allocator to give freed pages back. False where there is no such call.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn reclaim() -> bool {
    // SAFETY: `malloc_trim` takes no pointer and is safe to call from any thread.
    unsafe { libc::malloc_trim(0) };
    true
}

/// Asks the platform allocator to give freed pages back. False where there is no such call.
#[cfg(windows)]
pub fn reclaim() -> bool {
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }

    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn HeapSetInformation(
            heap: *mut std::ffi::c_void,
            class: i32,
            information: *const Optimize,
            length: usize,
        ) -> i32;
    }

    const HEAP_OPTIMIZE_RESOURCES: i32 = 3;
    let information = Optimize {
        version: 1,
        flags: 0,
    };
    // SAFETY: a null heap means every heap of the process and `information` states its own size.
    unsafe {
        HeapSetInformation(
            std::ptr::null_mut(),
            HEAP_OPTIMIZE_RESOURCES,
            &information,
            std::mem::size_of::<Optimize>(),
        ) != 0
    }
}

/// Asks the platform allocator to give freed pages back. False where there is no such call.
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_env = "gnu")
)))]
pub fn reclaim() -> bool {
    false
}

/// Calls [`reclaim`] on its own thread once per `every`, only when the named environment variable is
/// `on` at this call. Without it nothing is started. A second call starts nothing.
///
/// # Errors
///
/// The thread could not be started.
pub fn start_reclaim(switch: &CStr, every: Duration) -> std::io::Result<()> {
    let mut buffer = [0u8; 8];
    if !switched_on(environment(switch, &mut buffer)) {
        return Ok(());
    }
    start_once(&RECLAIMING, || spawn_reclaim(every))
}

/// Runs `start` only while `running` is not yet set.
fn start_once(
    running: &AtomicBool,
    start: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    if running.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    start().inspect_err(|_| running.store(false, Ordering::SeqCst))
}

fn spawn_reclaim(every: Duration) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("rk-heap-reclaim".into())
        .spawn(move || {
            loop {
                let began = std::time::Instant::now();
                while let Some(left) = every.checked_sub(began.elapsed()) {
                    std::thread::park_timeout(left);
                }
                if reclaim() {
                    RECLAIMS.fetch_add(1, Ordering::Relaxed);
                }
            }
        })
        .map(drop)
}

/// Whether periodic reclaim was switched on, and how many times it has run.
pub fn reclaim_state() -> (bool, u64) {
    (
        RECLAIMING.load(Ordering::SeqCst),
        RECLAIMS.load(Ordering::Relaxed),
    )
}

#[cfg(windows)]
pub fn totals() -> Option<(u64, u64)> {
    use std::ffi::c_void;

    #[repr(C)]
    struct HeapSummaryInfo {
        size: u32,
        allocated: usize,
        committed: usize,
        reserved: usize,
        max_reserve: usize,
    }

    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn GetProcessHeap() -> *mut c_void;
        fn HeapSummary(heap: *mut c_void, flags: u32, summary: *mut HeapSummaryInfo) -> i32;
    }

    let mut info = HeapSummaryInfo {
        size: std::mem::size_of::<HeapSummaryInfo>() as u32,
        allocated: 0,
        committed: 0,
        reserved: 0,
        max_reserve: 0,
    };
    // SAFETY: the process heap lives as long as the process and `info` states its own size.
    let answered = unsafe { HeapSummary(GetProcessHeap(), 0, &mut info) };
    (answered != 0).then_some((info.allocated as u64, info.committed as u64))
}

#[cfg(target_os = "macos")]
pub fn totals() -> Option<(u64, u64)> {
    #[repr(C)]
    struct MallocStatistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }

    unsafe extern "C" {
        fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut MallocStatistics);
    }

    let mut stats = MallocStatistics {
        blocks_in_use: 0,
        size_in_use: 0,
        max_size_in_use: 0,
        size_allocated: 0,
    };
    // SAFETY: a null zone sums every zone, and `stats` is the struct malloc.h declares.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut stats) };
    (stats.size_allocated > 0).then_some((stats.size_in_use as u64, stats.size_allocated as u64))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn totals() -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_fails_can_be_tried_again() {
        let running = AtomicBool::new(false);
        let failed = start_once(&running, || Err(std::io::ErrorKind::WouldBlock.into()));
        assert!(failed.is_err());
        assert!(!running.load(Ordering::SeqCst));
        assert!(start_once(&running, || Ok(())).is_ok());
        assert!(running.load(Ordering::SeqCst));
        assert!(start_once(&running, || panic!("started twice")).is_ok());
    }

    #[test]
    fn only_an_explicit_value_changes_a_switch() {
        for value in [None, Some(&b""[..]), Some(b"yes"), Some(b"OFF ")] {
            assert!(!switched_off(value), "{value:?}");
            assert!(!switched_on(value), "{value:?}");
        }
        assert!(switched_off(Some(b"off")) && switched_off(Some(b"0")));
        assert!(switched_on(Some(b"on")) && switched_on(Some(b"1")));
        assert!(!switched_on(Some(b"off")));
    }
}
