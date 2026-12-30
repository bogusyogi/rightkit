//! What a client of the event log can rely on: every event once and in order, and a plain "you
//! missed some" when that is no longer possible.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rightkit_daemon::event_log::{EventLog, MAX_BYTES, MAX_EVENTS};
use serde_json::json;

const NOW: Duration = Duration::ZERO;
const LONG: Duration = Duration::from_secs(20);

/// The cursor a new client starts from: a number the log does not know is answered with the newest.
fn newest(log: &EventLog) -> u64 {
    let first = log.poll(0, &[], NOW);
    assert!(first.dropped && first.events.is_empty());
    first.next
}

#[test]
fn a_client_that_keeps_asking_gets_every_event_once_and_in_order() {
    let log = EventLog::default();
    let mut cursor = newest(&log);
    for n in 0..400 {
        log.push("t", &json!(n));
    }
    let mut seen = Vec::new();
    loop {
        let reply = log.poll(cursor, &[], NOW);
        assert!(!reply.dropped);
        if reply.events.is_empty() {
            break;
        }
        assert_eq!(reply.events.last().map(|e| e.seq), Some(reply.next));
        seen.extend(reply.events.iter().map(|e| e.payload.as_u64().unwrap()));
        cursor = reply.next;
    }
    assert_eq!(seen, (0..400).collect::<Vec<u64>>());
}

#[test]
fn a_client_that_fell_behind_is_told_so_and_can_carry_on() {
    let log = EventLog::default();
    let start = newest(&log);
    for n in 0..MAX_EVENTS {
        log.push("t", &json!(n));
    }
    assert!(!log.poll(start, &[], NOW).dropped, "nothing is lost yet");
    log.push("t", &json!("one more"));
    let reply = log.poll(start, &[], LONG);
    assert!(reply.dropped && reply.events.is_empty());
    log.push("t", &json!("after"));
    let after = log.poll(reply.next, &[], NOW);
    assert_eq!(after.events.len(), 1);
    assert_eq!(*after.events[0].payload, json!("after"));
}

#[test]
fn a_cursor_from_another_run_is_not_continued() {
    let log = EventLog::default();
    let ahead = newest(&log) + 1000;
    log.push("t", &json!(1));
    assert!(log.poll(ahead, &[], LONG).dropped);
    assert!(log.poll(u64::MAX, &[], LONG).dropped);
}

#[test]
fn events_on_other_topics_are_passed_over_not_kept_waiting() {
    let log = EventLog::default();
    let start = newest(&log);
    log.push("mine", &json!(1));
    log.push("other", &json!(2));
    let mine = ["mine".to_string()];
    let reply = log.poll(start, &mine, NOW);
    assert_eq!(reply.events.len(), 1);
    let rest = log.poll(reply.next, &mine, NOW);
    assert!(rest.events.is_empty() && !rest.dropped);
    assert_eq!(rest.next, reply.next);
}

#[test]
fn an_event_too_large_to_keep_leaves_a_marker_in_its_place() {
    let log = EventLog::default();
    let start = newest(&log);
    log.push("t", &json!("x".repeat(MAX_BYTES + 1)));
    let reply = log.poll(start, &[], NOW);
    assert!(!reply.dropped);
    assert_eq!(reply.events[0].payload["truncated"], json!(true));
}

#[test]
fn a_waiting_client_is_woken_by_an_event_and_by_shutdown() {
    let log = Arc::new(EventLog::default());
    let start = newest(&log);
    let wait_from = |after: u64| {
        let log = Arc::clone(&log);
        std::thread::spawn(move || {
            let began = Instant::now();
            let reply = log.poll(after, &[], LONG);
            assert!(began.elapsed() < LONG / 2, "the wait was not ended");
            (reply.events.len(), reply.next)
        })
    };
    let waiting = wait_from(start);
    std::thread::sleep(Duration::from_millis(50));
    log.push("t", &json!(1));
    let (events, next) = waiting.join().unwrap();
    assert_eq!(events, 1);
    let waiting = wait_from(next);
    std::thread::sleep(Duration::from_millis(50));
    log.close();
    assert_eq!(waiting.join().unwrap(), (0, next));
}

#[test]
fn filtered_poll_advances_cursor_across_unrelated_evictions_without_false_drop() {
    const WAIT: Duration = Duration::from_secs(30);
    let batch = MAX_EVENTS / 2;
    let batches = 4usize;
    let total_unrelated = (batch * batches) as u64;
    assert!(total_unrelated as usize > MAX_EVENTS);

    // 1. Evicting unrelated events that the waiting poll already scanned must not report `dropped`,
    //    and shutdown/timeout returns the advanced cursor.
    let log = Arc::new(EventLog::default());
    let start = newest(&log);
    let waiter_log = Arc::clone(&log);
    let waiter = std::thread::spawn(move || waiter_log.poll(start, &["mine".to_string()], WAIT));
    std::thread::sleep(Duration::from_millis(30));
    for b in 0..batches {
        for i in 0..batch {
            log.push("other", &json!(b * batch + i));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    log.close();
    let reply = waiter.join().unwrap();
    assert!(!reply.dropped);
    assert!(reply.events.is_empty());
    assert_eq!(reply.next, start + total_unrelated);

    // 2. A matching event arriving after >MAX_EVENTS unrelated events is delivered cleanly.
    let log2 = Arc::new(EventLog::default());
    let start2 = newest(&log2);
    let waiter_log2 = Arc::clone(&log2);
    let waiter2 = std::thread::spawn(move || waiter_log2.poll(start2, &["mine".to_string()], WAIT));
    std::thread::sleep(Duration::from_millis(30));
    for b in 0..batches {
        for i in 0..batch {
            log2.push("other", &json!(b * batch + i));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    log2.push("mine", &json!("found"));
    let reply2 = waiter2.join().unwrap();
    assert!(!reply2.dropped);
    assert_eq!(reply2.events.len(), 1);
    assert_eq!(*reply2.events[0].payload, json!("found"));
    assert_eq!(reply2.next, start2 + total_unrelated + 1);

    // 3. Evicting unseen events before the poll inspects them still reports `dropped: true`.
    let log3 = EventLog::default();
    let start3 = newest(&log3);
    for i in 0..=MAX_EVENTS {
        log3.push("other", &json!(i));
    }
    let reply3 = log3.poll(start3, &["mine".to_string()], WAIT);
    assert!(reply3.dropped);
    assert!(reply3.events.is_empty());
    assert_eq!(reply3.next, start3 + (MAX_EVENTS + 1) as u64);
}
