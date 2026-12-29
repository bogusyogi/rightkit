use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

#[test]
fn outcomes_keep_the_plan_order() {
    // Later items finish first, so completion order is the reverse of the plan.
    let items: Vec<u64> = (0..24).collect();
    let out = run_bounded(items, 8, |n| {
        std::thread::sleep(Duration::from_millis(48 - 2 * n));
        n * 10
    });
    assert_eq!(out, (0..24).map(|n| n * 10).collect::<Vec<u64>>());
}

#[test]
fn no_more_than_the_limit_run_at_once() {
    let running = AtomicUsize::new(0);
    let most = AtomicUsize::new(0);
    let out = run_bounded((0..40).collect::<Vec<usize>>(), 4, |n| {
        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        running.fetch_sub(1, Ordering::SeqCst);
        n
    });
    assert_eq!(out.len(), 40);
    let most = most.load(Ordering::SeqCst);
    assert!(most <= 4, "{most} ran at once");
    assert!(most >= 2, "the items ran one at a time");
}

#[test]
fn a_receiver_honours_the_shorter_wait_a_group_post_asks_for() {
    assert_eq!(receiver_verdict(None), HUB_VERDICT_WAIT);
    assert_eq!(receiver_verdict(Some(3_000)), GROUP_VERDICT_WAIT);
    assert_eq!(receiver_verdict(Some(0)), Duration::from_secs(1));
    assert_eq!(receiver_verdict(Some(600_000)), HUB_VERDICT_WAIT);
    assert!(group_verdict(receiver_verdict(Some(3_000))));
    assert!(!group_verdict(receiver_verdict(None)));
}

#[test]
fn an_empty_plan_and_a_zero_limit_still_run() {
    let empty: Vec<u8> = run_bounded(Vec::<u8>::new(), 16, |n| n);
    assert!(empty.is_empty());
    assert_eq!(run_bounded(vec![1, 2, 3], 0, |n: i32| n + 1), vec![2, 3, 4]);
}
