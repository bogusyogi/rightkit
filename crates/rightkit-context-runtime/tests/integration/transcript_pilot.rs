use rightkit_context_runtime::catalog::ContextCatalog;
use rightkit_context_runtime::ledger::limits::WorkBudget;
use rightkit_context_runtime::ledger::pilot::{run, Expected, Task, TaskList, TASKS_SCHEMA};
use rightkit_context_runtime::ledger::transcripts::{maintain, MANIFEST_FILE, MANIFEST_SCHEMA};
use rightkit_context_runtime::ledger::LedgerDb;
use std::path::PathBuf;
use std::time::Duration;

fn archive() -> (tempfile::TempDir, LedgerDb, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("sessions");
    std::fs::create_dir_all(&root).unwrap();
    let rollout = format!(
        "{}\n{}\n",
        serde_json::json!({"type":"session_meta","payload":{"id":"conv-pantry"}}),
        serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user",
            "content":[{"type":"input_text","text":"the marmalade jar sits on shelf seven"}]}}),
    );
    std::fs::write(root.join("rollout-conv-pantry.jsonl"), rollout).unwrap();
    let manifest = dir.path().join(MANIFEST_FILE);
    std::fs::write(
        &manifest,
        serde_json::to_vec(&serde_json::json!({"schema":MANIFEST_SCHEMA,"enabled":true,
            "sources":[{"id":"home","device":"desk","provider":"codex","root":root,"scope":"home"}]}))
        .unwrap(),
    )
    .unwrap();
    let db = LedgerDb::open(dir.path().join("ledger.db")).unwrap();
    let catalog = ContextCatalog::open(dir.path().join("catalog.db")).unwrap();
    let budget = WorkBudget::bounded(Duration::from_secs(30));
    maintain(&db, &catalog, &manifest, &budget).unwrap();
    (dir, db, manifest)
}

fn tasks(scope: &str, session: &str) -> TaskList {
    TaskList {
        schema: TASKS_SCHEMA.into(),
        tasks: vec![Task {
            id: "jar".into(),
            query: "marmalade jar".into(),
            scopes: vec![scope.into()],
            memory_scopes: Vec::new(),
            expected: vec![Expected {
                text: "shelf seven".into(),
                session: Some(session.into()),
            }],
        }],
    }
}

#[test]
fn a_fact_counts_only_with_a_citation_of_the_right_session() {
    let (_dir, db, manifest) = archive();
    let score =
        |session: &str| run(&db, &manifest, Err("none"), &tasks("home", session), None).unwrap();

    let report = score("conv-pantry");
    let task = &report.tasks[0];
    assert!(!task.without_raw.found && task.with_raw.found);
    assert_eq!(
        task.with_raw.facts[0].session.as_deref(),
        Some("conv-pantry")
    );
    assert!(task.with_raw.facts[0].event_id.is_some());
    assert_eq!(report.totals.found_only_with_raw, 1);
    assert!(!serde_json::to_string(&report)
        .unwrap()
        .contains("marmalade"));

    let report = score("conv-cellar");
    assert!(!report.tasks[0].with_raw.found);
    assert!(report.tasks[0].with_raw.facts.is_empty());
    assert_eq!(report.totals.wrong_citations, 1);
}

#[test]
fn a_guest_or_an_unenrolled_scope_gets_nothing() {
    let (_dir, db, manifest) = archive();
    let refused = |scope: &str, caller: Option<&str>| {
        run(
            &db,
            &manifest,
            Err("none"),
            &tasks(scope, "conv-pantry"),
            caller,
        )
        .unwrap_err()
    };
    assert_eq!(
        refused("home", Some("guest:visitor")),
        "transcript_pilot_caller_refused"
    );
    assert_eq!(
        refused("elsewhere", None),
        "ledger_transcript_scope_not_enrolled"
    );
}
