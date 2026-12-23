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

#[cfg(test)]
mod tests {
    use super::{TaggedHeap, enter, tag, totals, usage};
    use std::alloc::{GlobalAlloc, Layout};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    // The counters are process-wide statics. Every test here holds this lock and frees each block
    // it allocates, so the counts it reads move only because of its own calls.
    static COUNTERS: Mutex<()> = Mutex::new(());

    fn lock() -> MutexGuard<'static, ()> {
        COUNTERS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // (bytes, blocks) held under one tag; (0, 0) when no row exists or nothing is live.
    fn held(row: u8) -> (u64, u64) {
        usage()
            .and_then(|rows| {
                rows.get(usize::from(row))
                    .map(|&(_, bytes, blocks)| (bytes, blocks))
            })
            .unwrap_or((0, 0))
    }

    fn held_in_total() -> (u64, u64) {
        usage().map_or((0, 0), |rows| {
            rows.iter().fold((0, 0), |(bytes, blocks), &(_, b, n)| {
                (bytes + b, blocks + n)
            })
        })
    }

    #[test]
    fn a_block_is_counted_under_the_tag_current_at_allocation() {
        let _lock = lock();
        let heap = TaggedHeap;
        let _scope = enter(3);
        let before = held(3);
        let layout = Layout::from_size_align(100, 8).unwrap();
        // SAFETY: the layout is non-zero-sized and the block is released below with the same layout.
        let ptr = unsafe { heap.alloc(layout) };
        assert!(!ptr.is_null());
        assert_eq!(held(3), (before.0 + 100, before.1 + 1));
        // SAFETY: `ptr` came from `alloc` on this heap with `layout` and is released once.
        unsafe { heap.dealloc(ptr, layout) };
        assert_eq!(held(3), before);
    }

    #[test]
    fn tag_sets_the_tag_of_the_calling_thread_until_its_scope_ends() {
        let _lock = lock();
        let heap = TaggedHeap;
        let _restore = enter(0);
        let before = held(17);
        tag(17);
        let layout = Layout::from_size_align(40, 8).unwrap();
        // SAFETY: the layout is non-zero-sized and the block is released below with the same layout.
        let ptr = unsafe { heap.alloc(layout) };
        assert_eq!(held(17), (before.0 + 40, before.1 + 1));
        // SAFETY: `ptr` came from `alloc` on this heap with `layout` and is released once.
        unsafe { heap.dealloc(ptr, layout) };
        assert_eq!(held(17), before);
    }

    #[test]
    fn a_scope_tags_its_allocations_and_restores_the_outer_tag_when_it_ends() {
        let _lock = lock();
        let heap = TaggedHeap;
        let inner_layout = Layout::from_size_align(11, 1).unwrap();
        let outer_layout = Layout::from_size_align(12, 1).unwrap();
        let outer_before = held(20);
        let inner_before = held(21);
        let _outer = enter(20);
        let inner_ptr = {
            let _inner = enter(21);
            // SAFETY: the layout is non-zero-sized and the block is released below.
            unsafe { heap.alloc(inner_layout) }
        };
        // SAFETY: the layout is non-zero-sized and the block is released below.
        let outer_ptr = unsafe { heap.alloc(outer_layout) };
        assert_eq!(held(21), (inner_before.0 + 11, inner_before.1 + 1));
        assert_eq!(held(20), (outer_before.0 + 12, outer_before.1 + 1));
        // SAFETY: both pointers came from this heap with the layouts given and are released once.
        unsafe {
            heap.dealloc(inner_ptr, inner_layout);
            heap.dealloc(outer_ptr, outer_layout);
        }
        assert_eq!(held(20), outer_before);
        assert_eq!(held(21), inner_before);
    }

    #[test]
    fn dealloc_releases_the_count_of_the_tag_the_block_was_allocated_under() {
        let _lock = lock();
        let heap = TaggedHeap;
        let layout = Layout::from_size_align(48, 8).unwrap();
        let before_allocating = held(9);
        let before_releasing = held(10);
        let ptr = {
            let _scope = enter(9);
            // SAFETY: the layout is non-zero-sized and the block is released below with the same layout.
            unsafe { heap.alloc(layout) }
        };
        assert_eq!(held(9), (before_allocating.0 + 48, before_allocating.1 + 1));
        {
            let _scope = enter(10);
            // SAFETY: `ptr` came from `alloc` on this heap with `layout` and is released once.
            unsafe { heap.dealloc(ptr, layout) };
        }
        assert_eq!(held(9), before_allocating, "tag 9 gives the block back");
        assert_eq!(held(10), before_releasing, "tag 10 was not charged for it");
    }

    #[test]
    fn a_block_keeps_the_alignment_it_asked_for() {
        let _lock = lock();
        let heap = TaggedHeap;
        let _scope = enter(4);
        let before = held(4);
        for align in [1usize, 8, 16, 64, 4096] {
            let layout = Layout::from_size_align(24, align).unwrap();
            // SAFETY: the layout is non-zero-sized and the block is released below with the same layout.
            let ptr = unsafe { heap.alloc(layout) };
            assert!(!ptr.is_null(), "align {align}");
            assert_eq!(ptr as usize % align, 0, "align {align}");
            // SAFETY: `ptr` came from `alloc` on this heap with `layout` and is released once.
            unsafe { heap.dealloc(ptr, layout) };
        }
        assert_eq!(held(4), before);
    }

    #[test]
    fn alloc_zeroed_returns_zero_bytes_even_over_memory_that_held_other_data() {
        let _lock = lock();
        let heap = TaggedHeap;
        let _scope = enter(2);
        let before = held(2);
        let layout = Layout::from_size_align(256, 8).unwrap();
        // SAFETY: the layout is non-zero-sized; the block is written and released once, here.
        unsafe {
            let dirty = heap.alloc(layout);
            assert!(!dirty.is_null());
            dirty.write_bytes(0xAB, 256);
            heap.dealloc(dirty, layout);
        }
        // SAFETY: the layout is non-zero-sized; the block is read over its 256 bytes and released once.
        unsafe {
            let zeroed = heap.alloc_zeroed(layout);
            assert!(!zeroed.is_null());
            let bytes = std::slice::from_raw_parts(zeroed, 256);
            assert!(bytes.iter().all(|&b| b == 0));
            heap.dealloc(zeroed, layout);
        }
        assert_eq!(held(2), before);
    }

    #[test]
    fn realloc_keeps_the_leading_bytes_and_moves_the_byte_count() {
        let _lock = lock();
        let heap = TaggedHeap;
        let _scope = enter(5);
        let before = held(5);
        let small = Layout::from_size_align(16, 8).unwrap();
        // SAFETY: the layout is non-zero-sized; the 16 bytes written are inside the block.
        let ptr = unsafe {
            let ptr = heap.alloc(small);
            assert!(!ptr.is_null());
            for i in 0..16 {
                ptr.add(i).write(i as u8);
            }
            ptr
        };
        // SAFETY: `ptr` came from `alloc` on this heap with `small`.
        let grown = unsafe { heap.realloc(ptr, small, 1024) };
        assert!(!grown.is_null());
        assert_eq!(held(5), (before.0 + 1024, before.1 + 1));
        // SAFETY: `grown` holds 1024 bytes, and its first 16 were copied from `ptr`.
        let kept = unsafe { std::slice::from_raw_parts(grown, 16) };
        assert!(kept.iter().enumerate().all(|(i, &b)| usize::from(b) == i));
        let grown_layout = Layout::from_size_align(1024, 8).unwrap();
        // SAFETY: `grown` came from this heap with `grown_layout`.
        let shrunk = unsafe { heap.realloc(grown, grown_layout, 8) };
        assert!(!shrunk.is_null());
        assert_eq!(held(5), (before.0 + 8, before.1 + 1));
        // SAFETY: `shrunk` holds 8 bytes, the first 8 of the original block.
        let head = unsafe { std::slice::from_raw_parts(shrunk, 8) };
        assert!(head.iter().enumerate().all(|(i, &b)| usize::from(b) == i));
        // SAFETY: `shrunk` came from this heap with an 8-byte layout and is released once.
        unsafe { heap.dealloc(shrunk, Layout::from_size_align(8, 8).unwrap()) };
        assert_eq!(held(5), before);
    }

    #[test]
    fn a_request_too_large_to_widen_returns_null_and_counts_nothing() {
        let _lock = lock();
        let heap = TaggedHeap;
        let _scope = enter(6);
        let before = held(6);
        let huge = Layout::from_size_align(isize::MAX as usize, 1).unwrap();
        // SAFETY: a refused request returns null and allocates nothing to release.
        assert!(unsafe { heap.alloc(huge) }.is_null());
        // SAFETY: as above.
        assert!(unsafe { heap.alloc_zeroed(huge) }.is_null());
        assert_eq!(held(6), before);

        let small = Layout::from_size_align(16, 8).unwrap();
        // SAFETY: the layout is non-zero-sized and the block is released below.
        let ptr = unsafe { heap.alloc(small) };
        assert!(!ptr.is_null());
        // SAFETY: a refused resize returns null and leaves `ptr` valid, so it is still released once.
        assert!(unsafe { heap.realloc(ptr, small, isize::MAX as usize) }.is_null());
        assert_eq!(held(6), (before.0 + 16, before.1 + 1));
        // SAFETY: `ptr` is still the live block from `alloc` with `small`.
        unsafe { heap.dealloc(ptr, small) };
        assert_eq!(held(6), before);
    }

    #[test]
    fn usage_is_absent_while_no_tagged_block_is_live() {
        let _lock = lock();
        assert_eq!(usage(), None);
    }

    #[test]
    fn usage_lists_all_32_tags_in_order_once_a_block_is_live() {
        let _lock = lock();
        let heap = TaggedHeap;
        let layout = Layout::from_size_align(8, 8).unwrap();
        let ptr = {
            let _scope = enter(31);
            // SAFETY: the layout is non-zero-sized and the block is released below.
            unsafe { heap.alloc(layout) }
        };
        let rows = usage().expect("a live block makes usage present");
        assert_eq!(rows.len(), 32);
        assert!(
            rows.iter()
                .enumerate()
                .all(|(i, row)| usize::from(row.0) == i)
        );
        assert_eq!(held(31).1, 1);
        // SAFETY: `ptr` came from `alloc` on this heap with `layout` and is released once.
        unsafe { heap.dealloc(ptr, layout) };
        assert_eq!(usage(), None);
    }

    #[test]
    fn a_tag_past_the_32_rows_is_not_counted_but_its_block_still_works() {
        let _lock = lock();
        let heap = TaggedHeap;
        let before = held_in_total();
        let _scope = enter(32);
        let layout = Layout::from_size_align(10, 1).unwrap();
        // SAFETY: the layout is non-zero-sized and the block is released below.
        let ptr = unsafe { heap.alloc(layout) };
        assert!(!ptr.is_null());
        // SAFETY: the block is 10 bytes long, all owned by this test.
        unsafe { ptr.write_bytes(9, 10) };
        assert_eq!(held_in_total(), before, "none of the 32 rows moved");
        // SAFETY: `ptr` came from `alloc` on this heap with `layout` and is released once.
        unsafe { heap.dealloc(ptr, layout) };
        assert_eq!(held_in_total(), before);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn totals_reports_in_use_within_the_zone_total_and_rises_with_a_large_block() {
        let (before, allocated) = totals().expect("malloc zone statistics answer");
        assert!(allocated > 0);
        assert!(before <= allocated);
        let block = std::hint::black_box(vec![1u8; 4 << 20]);
        let (during, _) = totals().expect("malloc zone statistics answer");
        assert!(
            during >= before + (2 << 20),
            "in use {before} before, {during} with the block"
        );
        drop(block);
    }

    #[cfg(windows)]
    #[test]
    fn totals_reports_the_process_heap_allocated_within_committed() {
        let (allocated, committed) = totals().expect("HeapSummary answers");
        assert!(allocated > 0);
        assert!(
            allocated <= committed,
            "allocated {allocated}, committed {committed}"
        );
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn totals_is_absent_where_no_heap_statistics_exist() {
        assert_eq!(totals(), None);
    }
}
