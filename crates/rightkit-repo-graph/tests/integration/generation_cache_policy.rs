use std::time::Duration;

use rightkit_repo_graph::memory::{
    cache_admits, cache_evictions, cache_slot_bytes, CacheSlot, ESTIMATED_BYTES_PER_ROW,
    GENERATION_CACHE_BYTE_BUDGET, GENERATION_CACHE_IDLE,
};

const MIB: u64 = 1024 * 1024;

fn slot(megabytes: u64, idle_seconds: u64) -> CacheSlot {
    CacheSlot {
        bytes: megabytes * MIB,
        idle: Duration::from_secs(idle_seconds),
    }
}

#[test]
fn the_budget_is_bytes_below_the_engine_cap() {
    if !crate::alone(concat!(
        module_path!(),
        "::the_budget_is_bytes_below_the_engine_cap"
    )) {
        return;
    }
    const { assert!(GENERATION_CACHE_BYTE_BUDGET < 1024 * MIB) };
    let old_row_cap = cache_slot_bytes(300_000);
    assert!(old_row_cap > 1024 * MIB, "{old_row_cap}");
    assert_eq!(cache_slot_bytes(2), 2 * ESTIMATED_BYTES_PER_ROW);
}

#[test]
fn a_generation_over_the_budget_is_not_retained() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_generation_over_the_budget_is_not_retained"
    )) {
        return;
    }
    assert!(cache_admits(
        GENERATION_CACHE_BYTE_BUDGET,
        GENERATION_CACHE_BYTE_BUDGET
    ));
    assert!(!cache_admits(
        GENERATION_CACHE_BYTE_BUDGET + 1,
        GENERATION_CACHE_BYTE_BUDGET
    ));
}

#[test]
fn idle_slots_go_after_the_time_to_idle() {
    if !crate::alone(concat!(
        module_path!(),
        "::idle_slots_go_after_the_time_to_idle"
    )) {
        return;
    }
    let idle = GENERATION_CACHE_IDLE.as_secs();
    let slots = [slot(10, idle - 1), slot(10, idle), slot(10, idle + 60)];
    assert_eq!(
        cache_evictions(&slots, GENERATION_CACHE_BYTE_BUDGET, GENERATION_CACHE_IDLE),
        vec![1, 2]
    );
}

#[test]
fn over_budget_drops_the_least_recently_used_first() {
    if !crate::alone(concat!(
        module_path!(),
        "::over_budget_drops_the_least_recently_used_first"
    )) {
        return;
    }
    let slots = [slot(100, 5), slot(100, 50), slot(100, 20)];
    let budget = 250 * MIB;
    assert_eq!(
        cache_evictions(&slots, budget, GENERATION_CACHE_IDLE),
        vec![1]
    );
    let budget = 150 * MIB;
    assert_eq!(
        cache_evictions(&slots, budget, GENERATION_CACHE_IDLE),
        vec![1, 2]
    );
}

#[test]
fn within_budget_and_fresh_keeps_everything() {
    if !crate::alone(concat!(
        module_path!(),
        "::within_budget_and_fresh_keeps_everything"
    )) {
        return;
    }
    let slots = [slot(100, 1), slot(100, 2)];
    assert!(cache_evictions(&slots, 256 * MIB, GENERATION_CACHE_IDLE).is_empty());
}

#[test]
fn idle_slots_do_not_count_against_the_budget_twice() {
    if !crate::alone(concat!(
        module_path!(),
        "::idle_slots_do_not_count_against_the_budget_twice"
    )) {
        return;
    }
    let slots = [slot(200, 500), slot(200, 1)];
    assert_eq!(
        cache_evictions(&slots, 256 * MIB, GENERATION_CACHE_IDLE),
        vec![0]
    );
}

#[test]
fn a_held_over_budget_copy_is_waited_for_and_released_the_moment_it_drops() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_held_over_budget_copy_is_waited_for_and_released_the_moment_it_drops"
    )) {
        return;
    }
    use rightkit_repo_graph::memory::{
        full_graph_guard, over_budget_copies_held, register_over_budget_copy, try_full_graph_guard,
        wait_over_budget_copies_released, without_copy_wait,
    };
    use std::any::Any;
    use std::sync::Arc;
    use std::time::Instant;

    assert_eq!(over_budget_copies_held(), 0);
    let copy: Arc<dyn Any + Send + Sync> = Arc::new(vec![0u8; 1024]);
    register_over_budget_copy(&copy);
    assert_eq!(over_budget_copies_held(), 1);
    assert_eq!(
        wait_over_budget_copies_released(Duration::from_millis(200)),
        1
    );

    assert_eq!(
        try_full_graph_guard(Duration::from_millis(200)).err(),
        Some(1),
        "a build started beside a held over-budget copy"
    );

    let started = Instant::now();
    drop(without_copy_wait(full_graph_guard));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "a cache-sized read waited for a held over-budget copy"
    );

    drop(copy);
    assert_eq!(wait_over_budget_copies_released(Duration::from_secs(5)), 0);
    assert_eq!(over_budget_copies_held(), 0);
    let started = Instant::now();
    drop(full_graph_guard());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(try_full_graph_guard(Duration::from_millis(200)).is_ok());

    let reservation = rightkit_repo_graph::memory::reserve_over_budget_copy();
    assert_eq!(over_budget_copies_held(), 1);
    assert_eq!(
        try_full_graph_guard(Duration::from_millis(200)).err(),
        Some(1),
        "a build started in the gap between a load and the registration of its copy"
    );
    let loaded: Arc<dyn Any + Send + Sync> = Arc::new(vec![0u8; 1024]);
    reservation.register(&loaded);
    assert_eq!(
        over_budget_copies_held(),
        1,
        "the copy was uncounted at registration"
    );
    drop(loaded);
    assert_eq!(wait_over_budget_copies_released(Duration::from_secs(5)), 0);

    let kept = rightkit_repo_graph::memory::load_held(
        Duration::from_millis(200),
        |held| held,
        || Ok::<_, usize>(Some(vec![0u8; 1024])),
    )
    .unwrap()
    .unwrap();
    assert_eq!(over_budget_copies_held(), 1);
    let busy = rightkit_repo_graph::memory::load_held(
        Duration::from_millis(200),
        |held| held,
        || Ok::<_, usize>(Some(vec![0u8; 8])),
    );
    assert_eq!(
        busy.err(),
        Some(1),
        "a second over-budget load ran beside a held copy"
    );
    drop(kept);
    assert_eq!(wait_over_budget_copies_released(Duration::from_secs(5)), 0);
}

#[test]
fn a_whole_graph_read_admitted_cannot_by_itself_pass_the_membrane_cap() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_whole_graph_read_admitted_cannot_by_itself_pass_the_membrane_cap"
    )) {
        return;
    }
    use rightkit_repo_graph::memory::{
        estimated_graph_bytes, MAX_WHOLE_GRAPH_READ_ROWS, MEMBRANE_FOOTPRINT_CAP_BYTES,
    };
    assert!(
        estimated_graph_bytes(MAX_WHOLE_GRAPH_READ_ROWS) <= MEMBRANE_FOOTPRINT_CAP_BYTES / 2,
        "{MAX_WHOLE_GRAPH_READ_ROWS}"
    );
    const { assert!(GENERATION_CACHE_BYTE_BUDGET <= MEMBRANE_FOOTPRINT_CAP_BYTES / 2) };
}
