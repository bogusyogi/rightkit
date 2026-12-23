use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicI64, Ordering};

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
