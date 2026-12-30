use rightkit_context_runtime::run_history::{compare, Devices, Row, RunHistory};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;

fn put(journal: &Path, file: &str, text: &str, replace: bool) {
    let path = journal.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!replace)
        .truncate(replace)
        .open(path)
        .unwrap();
    out.write_all(text.as_bytes()).unwrap();
}

fn devices<'a>(others: HashMap<String, String>) -> Devices<'a> {
    Devices {
        local: vec!["here".into()],
        others,
        gone: None,
    }
}

fn sorted(rows: &[Row]) -> Vec<String> {
    let mut all: Vec<String> = rows
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect();
    all.sort();
    all
}

/// The cases every reader of the run journals must answer alike.
#[test]
fn shared_parity_cases_hold_read_stepwise_twice_and_rebuilt() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../rundb/parity/cases.json")).unwrap();
    let mut failures = Vec::new();
    for case in cases["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let others = serde_json::from_value(case["devices"].clone()).unwrap_or_default();
        let devices = devices(others);
        let folder = tempfile::tempdir().unwrap();
        let journal = folder.path().join("journal");
        let steps = case["steps"].as_array().unwrap();
        let mut history = RunHistory::open(&folder.path().join("a.db")).unwrap();
        let mut replaced = false;
        for step in steps {
            let replace = step["replace"].as_bool() == Some(true);
            replaced |= replace;
            let file = step["file"].as_str().unwrap();
            put(&journal, file, step["text"].as_str().unwrap(), replace);
            history.import("legion", &journal).unwrap();
            history.import("legion", &journal).unwrap();
            if let Some(want) = step.get("want") {
                let want: Vec<Row> = serde_json::from_value(want.clone()).unwrap();
                let report = compare(&want, &history.rows(&devices).unwrap(), &devices);
                if !report.matches() {
                    failures.push(format!("{name}: {:#?}", report.differences));
                }
            }
        }
        if !replaced {
            let mut rebuilt = RunHistory::open(&folder.path().join("b.db")).unwrap();
            rebuilt.import("legion", &journal).unwrap();
            if sorted(&rebuilt.rows(&devices).unwrap()) != sorted(&history.rows(&devices).unwrap())
            {
                failures.push(format!("{name}: a rebuild differs"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn line(event: &str, run: &str, phase: &str, data: Value, outcome: Option<&str>) -> String {
    let mut record = json!({
        "schema_version": 1, "producer": "gate", "producer_version": "1", "origin_id": "here",
        "event_id": event, "kind": format!("gate.run.{phase}"), "run_id": run,
        "at": "2026-01-02T03:00:00.000Z", "evidence": "observed", "data": data,
    });
    if let Some(outcome) = outcome {
        record["outcome"] = json!(outcome);
    }
    format!("\n{record}\n")
}

#[test]
fn a_stop_between_rows_keeps_neither_rows_nor_position() {
    let folder = tempfile::tempdir().unwrap();
    let journal = folder.path().join("journal");
    let database = folder.path().join("runs.db");
    let text = line("a", "r1", "started", json!({"name": "check"}), None)
        + &line(
            "b",
            "r1",
            "finished",
            json!({"name": "check", "says": "token=Sup3rS3cretValue42"}),
            Some("fail"),
        );
    put(&journal, "2026-01-02/s.ndjson", &text, false);
    let mut history = RunHistory::open(&database).unwrap();
    let other = rightkit_db::rusqlite::Connection::open(&database).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON run_events WHEN NEW.event_id='b'
             BEGIN SELECT RAISE(ABORT, 'stopped'); END;",
        )
        .unwrap();
    assert!(history.import("gate", &journal).is_err());
    assert!(history.rows(&devices(HashMap::new())).unwrap().is_empty());
    other.execute_batch("DROP TRIGGER stop").unwrap();
    assert_eq!(history.import("gate", &journal).unwrap().events, 2);
    let rows = history.rows(&devices(HashMap::new())).unwrap();
    assert_eq!(rows.iter().filter(|r| r.row == "problem").count(), 1);
    let kept = serde_json::to_string(&rows).unwrap();
    assert!(!kept.contains("Sup3rS3cretValue42"), "{kept}");
}

#[test]
fn a_run_without_an_end_is_interrupted_only_on_proof() {
    let folder = tempfile::tempdir().unwrap();
    let journal = folder.path().join("journal");
    let start = line(
        "a",
        "r1",
        "started",
        json!({"name": "check", "pid": 7, "process_start": 9}),
        None,
    );
    put(&journal, "2026-01-02/s.ndjson", &start, false);
    let mut history = RunHistory::open(&folder.path().join("runs.db")).unwrap();
    history.import("gate", &journal).unwrap();
    let mut view = devices(HashMap::new());
    assert_eq!(history.rows(&view).unwrap()[0].outcome, "unknown");
    let gone = |pid: i64, start: i64| pid == 7 && start == 9;
    view.gone = Some(&gone);
    assert_eq!(history.rows(&view).unwrap()[0].outcome, "interrupted");
}
