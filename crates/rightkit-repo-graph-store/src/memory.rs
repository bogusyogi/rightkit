//! Resident memory discipline for whole-graph work (#635).
//!
//! A large repository's graph is millions of heap objects. Two things kept the
//! resident engine at several GB: concurrent whole-graph loads each held a full
//! copy at once, and the allocator never handed a finished load or a failed
//! build's freed pages back to the OS, so the footprint stayed at its peak.

use std::any::Any;
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Longest a build waits, before it takes the guard, for an over-budget query copy that a caller
/// still holds. Past it the build is deferred with a typed busy answer, never started beside the
/// copy.
pub const OVER_BUDGET_COPY_WAIT: Duration = Duration::from_secs(10);

const OVER_BUDGET_POLL: Duration = Duration::from_millis(100);

fn over_budget_copies() -> &'static Mutex<Vec<Weak<dyn Any + Send + Sync>>> {
    static COPIES: OnceLock<Mutex<Vec<Weak<dyn Any + Send + Sync>>>> = OnceLock::new();
    COPIES.get_or_init(|| Mutex::new(Vec::new()))
}

thread_local! {
    static COPY_WAIT_SKIPPED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `load` without the over-budget copy wait in `full_graph_guard`. A cache-sized read has
/// already decided how to treat a held over-budget copy (it does not wait for one), and an
/// over-budget read has already waited, so neither should stall again inside the guard.
pub fn without_copy_wait<R>(load: impl FnOnce() -> R) -> R {
    let before = COPY_WAIT_SKIPPED.with(|skipped| skipped.replace(true));
    let result = load();
    COPY_WAIT_SKIPPED.with(|skipped| skipped.set(before));
    result
}

/// Records a whole generation too large for the cache that was handed to a caller. The registry
/// holds only a weak handle, so it never extends the copy's life. A short-lived thread watches the
/// handle and returns the freed pages to the OS the moment the last holder drops it, however fast
/// that is.
pub fn register_over_budget_copy(copy: &Arc<dyn Any + Send + Sync>) {
    let weak = Arc::downgrade(copy);
    if let Ok(mut copies) = over_budget_copies().lock() {
        copies.retain(|held| held.strong_count() > 0);
        copies.push(weak.clone());
    }
    let _ = std::thread::Builder::new()
        .name("blueprint-over-budget-release".to_string())
        .spawn(move || {
            while weak.strong_count() > 0 {
                std::thread::sleep(OVER_BUDGET_POLL);
            }
            release_unused_memory();
        });
}

static RESERVED_COPIES: AtomicUsize = AtomicUsize::new(0);

/// A whole generation that is about to be materialised. It counts as a held copy from before the
/// load takes `full_graph_guard` until the loaded copy is registered, so a build that wins the gate
/// the moment the load releases it still sees the copy instead of running beside it.
#[must_use]
pub struct CopyReservation {
    registered: bool,
}

/// Counts one over-budget copy as held before its load starts.
pub fn reserve_over_budget_copy() -> CopyReservation {
    RESERVED_COPIES.fetch_add(1, Ordering::SeqCst);
    CopyReservation { registered: false }
}

impl CopyReservation {
    /// Registers the loaded copy, then ends the reservation, so the copy is never uncounted.
    pub fn register(mut self, copy: &Arc<dyn Any + Send + Sync>) {
        register_over_budget_copy(copy);
        self.registered = true;
    }
}

impl Drop for CopyReservation {
    fn drop(&mut self) {
        RESERVED_COPIES.fetch_sub(1, Ordering::SeqCst);
        if !self.registered {
            release_unused_memory();
        }
    }
}

/// Serialises every over-budget load across the engine, snapshots and federation, so two such
/// copies are never held at once. Never taken while `full_graph_guard` is held, nor inside a
/// query-cache load.
pub fn over_budget_load_guard() -> MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Loads one whole generation for a caller that holds it: one over-budget load at a time, a bounded
/// wait for a copy another caller still holds (`busy` answers with the count past it), the copy
/// reserved before the load and registered before the reservation ends.
pub fn load_held<T, E>(
    wait: Duration,
    busy: impl FnOnce(usize) -> E,
    load: impl FnOnce() -> Result<Option<T>, E>,
) -> Result<Option<Arc<T>>, E>
where
    T: Any + Send + Sync,
{
    let _one_load = over_budget_load_guard();
    let held = wait_over_budget_copies_released(wait);
    if held > 0 {
        return Err(busy(held));
    }
    let reservation = reserve_over_budget_copy();
    let loaded = without_copy_wait(load)?;
    Ok(loaded.map(|value| {
        let value = Arc::new(value);
        let held: Arc<dyn Any + Send + Sync> = value.clone();
        reservation.register(&held);
        value
    }))
}

/// How many over-budget query copies a caller still holds, counting those about to be loaded.
pub fn over_budget_copies_held() -> usize {
    let reserved = RESERVED_COPIES.load(Ordering::SeqCst);
    match over_budget_copies().lock() {
        Ok(mut copies) => {
            copies.retain(|held| held.strong_count() > 0);
            copies.len() + reserved
        }
        Err(_) => reserved,
    }
}

/// Waits until no over-budget query copy is held, at most `limit`. Returns how many are still held.
pub fn wait_over_budget_copies_released(limit: Duration) -> usize {
    let started = Instant::now();
    loop {
        let held = over_budget_copies_held();
        if held == 0 || started.elapsed() >= limit {
            return held;
        }
        std::thread::sleep(OVER_BUDGET_POLL);
    }
}

fn full_graph_gate() -> MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Held while one whole-graph load materialises its rows, so two requests never hold two full
/// copies of a large graph at the same time. Unless the caller read through `without_copy_wait`,
/// it waits for every over-budget query copy a caller still holds and never takes the guard beside
/// one: a held copy is released by its query, which is bounded by its own deadline.
pub fn full_graph_guard() -> MutexGuard<'static, ()> {
    if !COPY_WAIT_SKIPPED.with(Cell::get) {
        while over_budget_copies_held() > 0 {
            std::thread::sleep(OVER_BUDGET_POLL);
        }
    }
    full_graph_gate()
}

/// The guard of a whole-graph build. It waits at most `limit` for an over-budget query copy a
/// caller still holds and, if one is still held, returns how many instead of the guard: the build
/// is deferred and retried rather than materialised beside a second multi-GB copy. A copy registered
/// after the wait is caught by the check made once the gate is held.
pub fn try_full_graph_guard(limit: Duration) -> Result<MutexGuard<'static, ()>, usize> {
    let held = wait_over_budget_copies_released(limit);
    if held > 0 {
        return Err(held);
    }
    let gate = full_graph_gate();
    match over_budget_copies_held() {
        0 => Ok(gate),
        still => Err(still),
    }
}

/// Resident bytes one graph row costs while it is materialised: the row as a JSON value, as a
/// typed node or edge, and as the delta that is written back. Measured on the installed Mac
/// build 2411: loading a 1.5M-row graph passed 4.8 GB and was still rising, so 4 KiB is a floor,
/// not a margin.
pub const ESTIMATED_BYTES_PER_ROW: u64 = 4_096;

/// Largest whole graph (nodes + edges) a full build may materialise at once: half the footprint
/// cap at `ESTIMATED_BYTES_PER_ROW` (131,072 rows), as for a whole-graph read. A larger tree builds
/// in bounded batches; when it cannot (an incomplete scan) and its stored rows cost more than this,
/// the rebuild is deferred and the stored generation kept.
pub const FULL_GRAPH_BYTE_BUDGET: u64 = MEMBRANE_FOOTPRINT_CAP_BYTES / 2;

/// Largest set of rows one partial refresh may rebuild: the changed files and the files that
/// reference them. Above it the refresh falls back to a full build when that fits
/// `FULL_GRAPH_BYTE_BUDGET`, and is deferred otherwise.
pub const PARTIAL_REFRESH_BYTE_BUDGET: u64 = 768 * 1024 * 1024;

/// Share of a repository's files a partial refresh may rebuild before it is treated as a large
/// delta (a full build is cheaper than that many partial rewrites).
pub const PARTIAL_REFRESH_MAX_FILE_PERCENT: u64 = 25;

/// A repository with fewer files than this is never sent to a full build by the share rule
/// alone; only the row budget decides (a handful of files is always cheap to rewrite).
pub const PARTIAL_REFRESH_PERCENT_MIN_FILES: usize = 400;

/// Estimated resident bytes of `rows` graph rows.
pub fn estimated_graph_bytes(rows: u64) -> u64 {
    rows.saturating_mul(ESTIMATED_BYTES_PER_ROW)
}

/// Whether a whole graph of `rows` rows fits the full-build budget.
pub fn full_graph_fits(rows: u64) -> bool {
    estimated_graph_bytes(rows) <= FULL_GRAPH_BYTE_BUDGET
}

/// Whether a partial refresh rebuilding `rows` rows fits its budget.
pub fn partial_refresh_fits(rows: u64) -> bool {
    estimated_graph_bytes(rows) <= PARTIAL_REFRESH_BYTE_BUDGET
}

/// Resident bytes the read-only generation cache may hold across repositories, weighed per
/// generation at `ESTIMATED_BYTES_PER_ROW` (moka's weigher capacity). The old row cap of 300,000
/// rows was about 1.17 GiB at that weight, above the engine's own 1024 MB footprint cap.
/// A generation above it is never retained. The routine verbs (search, resolve, recall, expand,
/// impact, path, architecture, neighborhood, traverse) do not load a generation at all: they read
/// only their rows through `indexed_read`. Only the whole-graph consumers (embed, the map export,
/// the freshness overlay, graph views, the rules baseline) reach this cache, and a generation above
/// the budget is shared only while a caller holds it.
pub const GENERATION_CACHE_BYTE_BUDGET: u64 = 256 * 1024 * 1024;

/// The resident footprint the membrane is held to (its default cap, 1024 MB): past it the
/// supervisor restarts the process.
pub const MEMBRANE_FOOTPRINT_CAP_BYTES: u64 = 1024 * 1024 * 1024;

/// Largest set of stored rows one whole-graph read (embed, the map export, the freshness overlay,
/// graph views, findings, document truth, the rules baseline) may materialise. Half the footprint
/// cap at `ESTIMATED_BYTES_PER_ROW`: the other half is the idle footprint, the cache and the
/// concurrent routine reads, so an admitted read cannot by itself take the process over its cap.
/// Above it the read is refused with a typed answer instead of loading.
pub const WHOLE_GRAPH_READ_BYTE_BUDGET: u64 = MEMBRANE_FOOTPRINT_CAP_BYTES / 2;

/// Most stored rows a whole-graph read may materialise.
pub const MAX_WHOLE_GRAPH_READ_ROWS: u64 = WHOLE_GRAPH_READ_BYTE_BUDGET / ESTIMATED_BYTES_PER_ROW;

/// A cached generation unused for this long is dropped (moka's `time_to_idle`, which counts from
/// the last get or insert), so a resident process falls back to its idle footprint.
pub const GENERATION_CACHE_IDLE: Duration = Duration::from_secs(120);

/// One cached generation as the eviction policy sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheSlot {
    pub bytes: u64,
    pub idle: Duration,
}

/// Estimated resident bytes of a cached generation of `rows` rows.
pub fn cache_slot_bytes(rows: usize) -> u64 {
    estimated_graph_bytes(rows as u64)
}

/// Whether a generation of `bytes` may be retained at all; a larger one is answered from one
/// transient load.
pub fn cache_admits(bytes: u64, budget: u64) -> bool {
    bytes <= budget
}

/// Indices of the slots to drop: every slot idle for `time_to_idle` or longer, then the least
/// recently used survivors until the rest weigh no more than `budget`.
pub fn cache_evictions(slots: &[CacheSlot], budget: u64, time_to_idle: Duration) -> Vec<usize> {
    let mut evict: Vec<usize> = (0..slots.len())
        .filter(|index| slots[*index].idle >= time_to_idle)
        .collect();
    let mut kept: Vec<usize> = (0..slots.len())
        .filter(|index| !evict.contains(index))
        .collect();
    kept.sort_by(|left, right| slots[*right].idle.cmp(&slots[*left].idle));
    let mut total: u64 = kept.iter().map(|index| slots[*index].bytes).sum();
    for index in kept {
        if total <= budget {
            break;
        }
        total = total.saturating_sub(slots[index].bytes);
        evict.push(index);
    }
    evict.sort_unstable();
    evict
}

/// Held for a whole incremental refresh, so two repositories never hold two
/// materialised generations at once. Never taken inside `full_graph_guard`.
pub fn refresh_guard() -> MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Return freed heap pages to the OS. Call after a whole-graph load, build or
/// failed build has been dropped; it frees nothing that is still referenced.
pub fn release_unused_memory() {
    platform::release();
}

#[cfg(target_os = "macos")]
mod platform {
    extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut core::ffi::c_void, goal: usize) -> usize;
    }
    pub fn release() {
        // SAFETY: a null zone means "all zones"; goal 0 releases as much as possible.
        unsafe {
            malloc_zone_pressure_relief(core::ptr::null_mut(), 0);
        }
    }
}

#[cfg(windows)]
mod platform {
    extern "system" {
        fn GetProcessHeap() -> *mut core::ffi::c_void;
        fn HeapCompact(heap: *mut core::ffi::c_void, flags: u32) -> usize;
    }
    pub fn release() {
        // SAFETY: the process heap handle is always valid; compaction only
        // decommits free blocks.
        unsafe {
            HeapCompact(GetProcessHeap(), 0);
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub fn release() {}
}
