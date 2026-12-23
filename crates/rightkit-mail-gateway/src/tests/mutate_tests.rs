//! `label`, `archive` and `move` through the gate with a fake Gmail: every refusal, the success
//! path, local state, failure, the hourly limit and the counts-only audit row.

use super::*;
use crate::audit;
use crate::gate::handle_full;
use crate::mutate::{self, Op};
use crate::redact::{assert_clean, text_has_secret};

const LABEL: &str = "Label_1";

fn seed(w: &World) {
    w.acc.raw(|c| {
        db::apply_messages(c, ALLOWED, &[fm("t2", 12, "Second", "body two")]).unwrap();
        c.execute_batch(&format!(
            "INSERT OR IGNORE INTO labels(account_id,id,name,type) VALUES
               ('{ALLOWED}','{LABEL}','Projects','user'),
               ('{ALLOWED}','CATEGORY_PROMOTIONS','Promotions','system'),
               ('{ALLOWED}','TRASH','Trash','system'),
               ('{ALLOWED}','INBOX','Inbox','system'),
               ('{OTHER}','Label_9','Elsewhere','user');"
        ))
        .unwrap();
        for t in ["t1", "t2"] {
            db::local_add_label(c, ALLOWED, t, "INBOX").unwrap();
        }
    });
}

pub(super) fn setup() -> (World, FakeCreator, FakeClock) {
    // These tests share one process-wide mutation lock and run in parallel.
    crate::gate_effects::set_mutation_wait(Duration::from_secs(60));
    let w = world();
    set_profile(&w, Profile::Draft);
    seed(&w);
    (w, FakeCreator::ok(), FakeClock::new())
}

pub(super) fn run(
    w: &World,
    c: &FakeCreator,
    clock: &FakeClock,
    method: &str,
    params: Value,
) -> Result<Value, AgentError> {
    handle_full(&w.acc, c, clock, &req(&w.key, method, params)).result
}

pub(super) fn rows(w: &World) -> Vec<audit::Row> {
    w.acc.raw(|c| audit::recent(c, 500).unwrap())
}

fn has_label(w: &World, thread: &str, label: &str) -> bool {
    w.acc.raw(|c| {
        let n: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM thread_labels WHERE account_id=?1 AND thread_id=?2 AND label=?3",
                [ALLOWED, thread, label],
                |r| r.get(0),
            )
            .unwrap();
        n > 0
    })
}

fn unread(w: &World, thread: &str) -> bool {
    w.acc.raw(|c| {
        c.query_row(
            "SELECT unread FROM messages WHERE account_id=?1 AND thread_id=?2",
            [ALLOWED, thread],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            != 0
    })
}

pub(super) fn label_p(extra: Value) -> Value {
    let mut p = json!({"account": ALLOWED, "thread_ids": ["t1"]});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    p
}

#[test]
fn read_only_profile_is_refused_for_all_three() {
    let (w, c, clock) = setup();
    set_profile(&w, Profile::ReadOnly);
    for m in ["label", "archive", "move"] {
        let p = label_p(json!({"add": [LABEL], "target": LABEL}));
        assert_eq!(
            run(&w, &c, &clock, m, p).unwrap_err(),
            AgentError::ForbiddenProfile,
            "{m}"
        );
    }
    assert!(c.mods().is_empty());
    assert_eq!(rows(&w).len(), 3);
}

#[test]
fn other_accounts_and_a_locked_app_are_refused() {
    let (w, c, clock) = setup();
    let p = json!({"account": OTHER, "thread_ids": ["t9"]});
    assert_eq!(
        run(&w, &c, &clock, "archive", p).unwrap_err(),
        AgentError::AccountNotAllowed
    );
    w.acc.locked.store(true, Ordering::SeqCst);
    let p = label_p(json!({}));
    assert_eq!(
        run(&w, &c, &clock, "archive", p).unwrap_err(),
        AgentError::AppLocked
    );
    assert!(c.mods().is_empty());
}

#[test]
fn every_bad_request_is_refused_before_gmail_and_audited_once() {
    let (w, c, clock) = setup();
    let many: Vec<String> = (0..51).map(|i| format!("t{i}")).collect();
    let long = "x".repeat(201);
    let need = "`thread_ids` is required (an array of thread ids)";
    let each = "each thread id must be a string of 1 to 200 characters";
    let gone = "a thread was not found in this account";
    let label = "a label was not found in this account, or agents may not change it";
    let system = "that system label cannot be changed by an agent";
    let either = "`label` needs `add` or `remove` with at least one id";
    let target = "`target` is required (a label id or INBOX)";
    let user = "`target` must be a user label or INBOX";
    let archive = |ids: Value| json!({"account": ALLOWED, "thread_ids": ids});
    let cases = [
        // Threads.
        (
            "archive",
            archive(json!([])),
            "`thread_ids` needs at least one thread id",
        ),
        ("archive", json!({"account": ALLOWED}), need),
        ("archive", archive(json!("t1")), need),
        (
            "archive",
            archive(json!(many)),
            "too many threads (50 at most per request)",
        ),
        ("archive", archive(json!([long])), each),
        ("archive", archive(json!([5])), each),
        ("archive", archive(json!(["no-such"])), gone),
        ("archive", archive(json!(["t9"])), gone),
        (
            "archive",
            label_p(json!({"target": "x"})),
            "unknown parameter `target`",
        ),
        // Labels.
        ("label", label_p(json!({})), either),
        ("label", label_p(json!({"add": []})), either),
        (
            "label",
            label_p(json!({"add": "Label_1"})),
            "`add` must be an array of label ids",
        ),
        ("label", label_p(json!({"add": ["no_such"]})), label),
        ("label", label_p(json!({"add": ["Label_9"]})), label),
        (
            "label",
            label_p(json!({"add": [LABEL], "remove": [LABEL]})),
            "a label cannot be in both `add` and `remove`",
        ),
        (
            "label",
            label_p(json!({"add": ["CATEGORY_PROMOTIONS"]})),
            label,
        ),
        (
            "label",
            label_p(json!({"add": ["bad id"]})),
            "`add` entries must be label ids (letters, digits, _ and -)",
        ),
        (
            "label",
            label_p(json!({"add": [LABEL], "surprise": 1})),
            "unknown parameter `surprise`",
        ),
        // Move.
        ("move", label_p(json!({})), target),
        ("move", label_p(json!({"target": "STARRED"})), user),
        ("move", label_p(json!({"target": "UNREAD"})), user),
        ("move", label_p(json!({"target": "no_such"})), label),
        ("move", label_p(json!({"target": "Label_9"})), label),
    ];
    let mut n = cases.len();
    for (m, p, want) in cases {
        let r = run(&w, &c, &clock, m, p.clone());
        assert_eq!(r.unwrap_err(), bad(want), "{m} {p}");
    }
    // The forbidden system labels, in both spellings, for label and move. TRASH is
    // in the catalog seeded above and is refused all the same.
    for forbidden in ["TRASH", "SPAM", "SENT", "DRAFT", "trash", "Spam"] {
        for (m, p) in [
            ("label", label_p(json!({"add": [forbidden]}))),
            ("label", label_p(json!({"remove": [forbidden]}))),
            ("move", label_p(json!({"target": forbidden}))),
        ] {
            n += 1;
            let r = run(&w, &c, &clock, m, p);
            assert_eq!(r.unwrap_err(), bad(system), "{m} {forbidden}");
        }
    }
    assert!(c.mods().is_empty(), "no refused request reaches Gmail");
    assert_eq!(rows(&w).len(), n, "one audit row per refused request");
    for r in rows(&w) {
        assert_eq!(r.outcome, "bad_request");
        assert_eq!(r.detail, None);
    }
    // Nothing changed locally.
    assert!(has_label(&w, "t1", "INBOX") && has_label(&w, "t2", "INBOX"));
}

#[test]
fn label_success_calls_gmail_once_updates_local_state_and_audits_counts() {
    let (w, c, clock) = setup();
    let p = json!({"account": ALLOWED, "thread_ids": ["t1", "t2", "t1"],
                   "add": [LABEL], "remove": ["UNREAD"]});
    let out = run(&w, &c, &clock, "label", p).unwrap();
    assert_eq!(out["threads"], 2, "a repeated id counts once");
    assert_clean(&out, &[w.key.as_str()]);
    let mods = c.mods();
    assert_eq!(mods.len(), 1);
    assert_eq!(mods[0].account, ALLOWED);
    assert_eq!(mods[0].add, vec![LABEL.to_string()]);
    assert_eq!(mods[0].remove, vec!["UNREAD".to_string()]);
    assert_eq!(mods[0].message_ids.len(), 2);
    // Local state follows the app's own actions.
    assert!(has_label(&w, "t1", LABEL) && has_label(&w, "t2", LABEL));
    assert!(!unread(&w, "t1") && !unread(&w, "t2"));
    let all = rows(&w);
    assert_eq!(all.len(), 1);
    let row = &all[0];
    assert_eq!((row.method.as_str(), row.outcome.as_str()), ("label", "ok"));
    assert_eq!(row.scope.as_deref(), Some(ALLOWED));
    assert_eq!(row.detail.as_deref(), Some("threads=2 add=1 remove=1"));
}

#[test]
fn archive_removes_inbox_and_move_adds_the_target() {
    let (w, c, clock) = setup();
    let out = run(&w, &c, &clock, "archive", label_p(json!({}))).unwrap();
    assert_eq!(out["remove"], json!(["INBOX"]));
    assert!(!has_label(&w, "t1", "INBOX"));
    let m = c.mods();
    assert_eq!(
        (m[0].add.len(), m[0].remove.clone()),
        (0, vec!["INBOX".to_string()])
    );
    assert_eq!(
        rows(&w)[0].detail.as_deref(),
        Some("threads=1 add=0 remove=1")
    );

    let p = json!({"account": ALLOWED, "thread_ids": ["t2"], "target": LABEL});
    run(&w, &c, &clock, "move", p).unwrap();
    assert!(has_label(&w, "t2", LABEL) && !has_label(&w, "t2", "INBOX"));
    let m = c.mods();
    assert_eq!(m[1].add, vec![LABEL.to_string()]);
    assert_eq!(m[1].remove, vec!["INBOX".to_string()]);
    assert_eq!(
        rows(&w)[0].detail.as_deref(),
        Some("threads=1 add=1 remove=1")
    );

    // Back to the inbox: INBOX is added and nothing is removed.
    let p = json!({"account": ALLOWED, "thread_ids": ["t1"], "target": "INBOX"});
    run(&w, &c, &clock, "move", p).unwrap();
    assert!(has_label(&w, "t1", "INBOX"));
    let m = c.mods();
    assert_eq!(
        (m[2].add.clone(), m[2].remove.len()),
        (vec!["INBOX".to_string()], 0)
    );
}

#[test]
fn starring_sets_the_label_and_the_thread_flag() {
    let (w, c, clock) = setup();
    let starred = |w: &World| -> i64 {
        w.acc.raw(|conn| {
            conn.query_row(
                "SELECT starred FROM threads WHERE account_id=?1 AND id='t1'",
                [ALLOWED],
                |r| r.get(0),
            )
            .unwrap()
        })
    };
    let p = label_p(json!({"add": ["STARRED"]}));
    run(&w, &c, &clock, "label", p).unwrap();
    assert!(has_label(&w, "t1", "STARRED"));
    assert_eq!(starred(&w), 1);
    let p = label_p(json!({"remove": ["STARRED"]}));
    run(&w, &c, &clock, "label", p).unwrap();
    assert!(!has_label(&w, "t1", "STARRED"));
    assert_eq!(starred(&w), 0);
}

#[test]
fn a_gmail_failure_is_audited_and_changes_nothing_locally() {
    for why in [
        DraftFailure::Timeout,
        DraftFailure::Gmail,
        DraftFailure::NoCredentials,
    ] {
        let (w, c, clock) = setup();
        *c.mod_outcome.lock().unwrap() = Err(why);
        let e = run(&w, &c, &clock, "archive", label_p(json!({}))).unwrap_err();
        assert_eq!(e, AgentError::MutationFailed(why.as_str()));
        assert_eq!(c.mods().len(), 1);
        assert!(has_label(&w, "t1", "INBOX"), "local state is untouched");
        let all = rows(&w);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].outcome, "mutation_failed");
        let want = format!(
            "threads=1 add=0 remove=1 reason={} applied_chunks=0 of 1",
            why.as_str()
        );
        assert_eq!(all[0].detail.as_deref(), Some(want.as_str()));
        let said = e.message();
        if why == DraftFailure::NoCredentials {
            assert!(said.contains("not made"), "{said}");
        } else {
            assert!(
                said.contains("partly applied") && said.contains("next sync"),
                "{said}"
            );
            assert!(!said.contains("Nothing was changed"), "{said}");
        }
    }
}

/// 50 extra threads, named r0..r49, for the limit tests.
pub(super) fn seed_many(w: &World) -> Vec<String> {
    let ids: Vec<String> = (0..50).map(|i| format!("r{i}")).collect();
    w.acc.raw(|c| {
        for (i, id) in ids.iter().enumerate() {
            db::apply_messages(c, ALLOWED, &[fm(id, 100 + i as i64, "S", "b")]).unwrap();
        }
    });
    ids
}

#[test]
fn the_hourly_limit_is_200_threads_and_slides_with_the_clock() {
    let (w, c, clock) = setup();
    let ids = seed_many(&w);
    let big = json!({"account": ALLOWED, "thread_ids": ids, "add": ["IMPORTANT"]});
    for _ in 0..4 {
        run(&w, &c, &clock, "label", big.clone()).unwrap();
        clock.advance(1_000);
    }
    assert_eq!(c.mods().len(), 4);
    let p = label_p(json!({"add": ["IMPORTANT"]}));
    let r = run(&w, &c, &clock, "label", p.clone());
    let e = r.unwrap_err();
    assert_eq!(e, AgentError::Quota(crate::mutate_local::LIMIT_MESSAGE));
    assert!(e.message().contains("200 threads per hour"));
    assert_eq!(c.mods().len(), 4, "a limited request never reaches Gmail");
    // The limit is per agent, across all three methods.
    let a = run(&w, &c, &clock, "archive", label_p(json!({})));
    assert_eq!(code(&a), "rate_limited");
    assert_eq!(c.mods().len(), 4);
    // An hour later the window has moved on.
    clock.advance(60 * 60 * 1000);
    run(&w, &c, &clock, "label", p).unwrap();
    assert_eq!(c.mods().len(), 5);
}

#[test]
fn failed_changes_count_and_refused_ones_do_not() {
    let (w, c, clock) = setup();
    let ids = seed_many(&w);
    *c.mod_outcome.lock().unwrap() = Err(DraftFailure::Gmail);
    let big = json!({"account": ALLOWED, "thread_ids": ids, "add": ["IMPORTANT"]});
    for _ in 0..3 {
        assert_eq!(
            code(&run(&w, &c, &clock, "label", big.clone())),
            "mutation_failed"
        );
    }
    // A refusal (unknown label) is not a thread change.
    let unknown = json!({"account": ALLOWED, "thread_ids": ids, "add": ["no_such"]});
    assert_eq!(code(&run(&w, &c, &clock, "label", unknown)), "bad_request");
    *c.mod_outcome.lock().unwrap() = Ok(());
    run(&w, &c, &clock, "label", big.clone()).unwrap();
    assert_eq!(code(&run(&w, &c, &clock, "label", big)), "rate_limited");
    assert_eq!(c.mods().len(), 4);
}

#[test]
fn another_agent_has_its_own_allowance() {
    let (w, c, clock) = setup();
    let ids = seed_many(&w);
    let big = json!({"account": ALLOWED, "thread_ids": ids, "add": ["IMPORTANT"]});
    for _ in 0..4 {
        run(&w, &c, &clock, "label", big.clone()).unwrap();
    }
    let (_, key2) = second_agent(&w, ALLOWED, Profile::Draft);
    let r = handle_full(&w.acc, &c, &clock, &req(&key2, "label", big)).result;
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn no_id_or_label_reaches_a_reply_or_an_audit_row() {
    let (w, c, clock) = setup();
    w.acc.raw(|conn| {
        db::apply_messages(conn, ALLOWED, &[fm("t-marker-77", 50, "S", "b")]).unwrap();
        conn.execute(
            "INSERT INTO labels(account_id,id,name,type) VALUES(?1,'Label_MARKER9','Name MARKER','user')",
            [ALLOWED],
        )
        .unwrap();
    });
    let p = json!({"account": ALLOWED, "thread_ids": ["t-marker-77"], "add": ["Label_MARKER9"]});
    let ok = run(&w, &c, &clock, "label", p).unwrap();
    let missing = json!({"account": ALLOWED, "thread_ids": ["t-marker-nope"]});
    let refused = crate::gate::handle_json(&w.acc, &c, &req(&w.key, "archive", missing));
    let hash = registry::hash_key(&w.key);
    let extra = [w.key.as_str(), hash.as_str()];
    assert_clean(&refused, &extra);
    assert_clean(&ok, &extra);
    for r in rows(&w) {
        let cols = [r.detail, Some(r.method), Some(r.outcome), r.scope];
        for s in cols.into_iter().flatten() {
            assert!(
                !s.to_lowercase().contains("marker"),
                "audit column leaked an id"
            );
            assert!(!text_has_secret(&s, &extra));
        }
    }
}

#[test]
fn debug_of_a_request_prints_counts_only() {
    let r = mutate::validate(
        Op::Label,
        ALLOWED,
        &label_p(json!({"add": ["Label_MARKER9"]})),
    )
    .unwrap();
    let shown = format!("{r:?}");
    assert!(
        !shown.contains("MARKER") && !shown.contains("t1"),
        "{shown}"
    );
    assert!(shown.contains("threads=1 add=1 remove=0"));
}
