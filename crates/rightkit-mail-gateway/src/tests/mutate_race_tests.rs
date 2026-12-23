//! `label`, `archive` and `move` under concurrency and partial failure: the per-process mutation
//! lock keeps racing requests inside the hourly limit, and a Gmail failure says the change may
//! be partly applied.

use super::mutate_tests::{label_p, rows, run, seed_many, setup};
use super::*;
use crate::gate_effects::hold_mutation_for;
use crate::mutate::{chunk_count, BATCH};

#[test]
fn racing_mutations_cannot_exceed_the_hourly_limit() {
    let (w, c, clock) = setup();
    let ids = seed_many(&w);
    // A slow Gmail keeps every racer inside the window in which the limit is
    // read before any audit row exists.
    c.mod_delay_ms.store(40, Ordering::SeqCst);
    let big = json!({"account": ALLOWED, "thread_ids": ids, "add": ["IMPORTANT"]});
    let (done, limited) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let r = run(&w, &c, &clock, "label", big.clone());
                match code(&r) {
                    "ok" => done.fetch_add(1, Ordering::SeqCst),
                    "rate_limited" => limited.fetch_add(1, Ordering::SeqCst),
                    other => panic!("unexpected outcome {other}"),
                };
            });
        }
    });
    // 8 requests of 50 threads against a limit of 200: exactly 4 fit.
    assert_eq!(done.load(Ordering::SeqCst), 4);
    assert_eq!(limited.load(Ordering::SeqCst), 4);
    assert_eq!(c.mods().len(), 4, "a limited request never reaches Gmail");
    let ok_rows = rows(&w).iter().filter(|r| r.outcome == "ok").count();
    assert_eq!(ok_rows, 4);
}

#[test]
fn a_waiting_mutation_gives_up_when_its_wait_ends() {
    let held = hold_mutation_for(Duration::from_secs(60)).expect("the lock is free in time");
    assert!(hold_mutation_for(Duration::from_millis(30)).is_none());
    drop(held);
    assert!(hold_mutation_for(Duration::from_secs(60)).is_some());
}

#[test]
fn a_partial_gmail_failure_says_so_and_audits_the_counts() {
    let (w, c, clock) = setup();
    *c.mod_outcome.lock().unwrap() = Err(DraftFailure::Timeout);
    c.mod_applied.store(1, Ordering::SeqCst);
    let e = run(&w, &c, &clock, "archive", label_p(json!({}))).unwrap_err();
    assert_eq!(e, AgentError::MutationFailed("timeout"));
    let said = e.message();
    assert!(said.contains("partly applied"), "{said}");
    assert!(said.contains("next sync shows the real state"), "{said}");
    let all = rows(&w);
    assert_eq!(
        all[0].detail.as_deref(),
        Some("threads=1 add=0 remove=1 reason=timeout applied_chunks=1 of 1")
    );
    // The attempt still counts toward the hourly allowance.
    let used = w
        .acc
        .raw(|conn| crate::mutate_local::used_last_hour(conn, &w.agent_id, clock.now_ms()));
    assert_eq!(used, Ok(1));
}

#[test]
fn the_busy_and_no_credentials_messages_claim_nothing_changed() {
    // Installs the host: the messages carry the product name.
    let _host = TestAccess::new();
    for reason in ["busy", "no_credentials"] {
        let said = AgentError::MutationFailed(reason).message();
        assert!(
            said.contains("not made") && said.contains("safe to try again"),
            "{said}"
        );
    }
    for reason in ["timeout", "gmail_error"] {
        let said = AgentError::MutationFailed(reason).message();
        assert!(said.contains("partly applied"), "{said}");
    }
}

#[test]
fn batches_are_counted_per_1000_messages() {
    assert_eq!(BATCH, 1000);
    for (messages, chunks) in [(0, 0), (1, 1), (1000, 1), (1001, 2), (2000, 2), (2001, 3)] {
        assert_eq!(chunk_count(messages), chunks, "{messages}");
    }
}
