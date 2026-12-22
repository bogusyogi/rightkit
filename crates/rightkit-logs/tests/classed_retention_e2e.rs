//! rightkit#1278 acceptance: a store keeps 7 days of rare events while a 10/min event is rolled
//! into per-minute counts, and the privacy scan reports a planted path and IP.

use rightkit_logs::{
    scan_store_privacy, ClassRetention, ClassRule, ClassedLog, JsonlStore, PrivacyKind,
};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

fn lines(store: &JsonlStore) -> Vec<Value> {
    let mut paths = store.generation_paths();
    paths.reverse();
    paths.push(store.path().to_path_buf());
    paths
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .flat_map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).expect("a JSON line"))
                .collect::<Vec<Value>>()
        })
        .collect()
}

#[test]
fn rare_events_last_seven_days_while_a_noisy_event_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(JsonlStore::new(
        dir.path().join("events.jsonl"),
        1024 * 1024,
    ));
    let week = Duration::from_secs(7 * 24 * 60 * 60);
    let day = Duration::from_secs(24 * 60 * 60);
    let log = ClassedLog::new(
        store.clone(),
        vec![ClassRule::counts_only("tick")],
        vec![
            ClassRetention {
                event: Some("crash".into()),
                max_age: week,
            },
            ClassRetention {
                event: None,
                max_age: day,
            },
        ],
    );

    // A minute-aligned "now"; ages run from 8 days old to today.
    let now = 20_000 * DAY_MS;
    let ages_in_days: [i64; 9] = [8, 7, 6, 5, 4, 3, 2, 1, 0];
    for age in ages_in_days {
        // One minute past the age, so day 7 sits just inside the week.
        let at = now - age * DAY_MS + if age == 0 { -10 * MINUTE_MS } else { MINUTE_MS };
        assert!(log
            .append(&json!({"event": "crash", "ts_ms": at, "age": age}))
            .unwrap());
        for minute in 0..3 {
            for n in 0..10 {
                let ts = at + minute * MINUTE_MS + n * 6_000;
                let written = log
                    .append(&json!({"event": "tick", "ts_ms": ts, "n": n}))
                    .unwrap();
                assert!(!written, "a counts-only record was written");
            }
        }
    }
    log.flush_counts().unwrap();

    let before = lines(&store);
    let ticks: Vec<&Value> = before.iter().filter(|v| v["event"] == "tick").collect();
    assert_eq!(ticks.len(), ages_in_days.len() * 3, "one line per minute");
    for tick in &ticks {
        assert_eq!(tick["rolled"], true);
        assert_eq!(tick["count"], 10);
        assert_eq!(tick["written"], 0);
    }

    let report = log.prune(now).unwrap();
    assert!(report.removed > 0);

    let after = lines(&store);
    let mut crashes: Vec<i64> = after
        .iter()
        .filter(|v| v["event"] == "crash")
        .map(|v| v["age"].as_i64().unwrap())
        .collect();
    crashes.sort_unstable();
    assert_eq!(crashes, [0, 1, 2, 3, 4, 5, 6, 7]);
    for tick in after.iter().filter(|v| v["event"] == "tick") {
        let ts = tick["ts_ms"].as_i64().unwrap();
        assert!(ts >= now - DAY_MS, "a count older than a day survived");
    }
    assert!(after.iter().any(|v| v["event"] == "tick"));

    // The privacy scan over the same store: clean first, then with a planted path and IP.
    assert!(scan_store_privacy(&store, 1).unwrap().is_clean());
    log.append(&json!({
        "event": "crash",
        "ts_ms": now,
        "ctx": {"file": "/Users/example/secret/notes.txt", "peer": "203.0.113.7"},
    }))
    .unwrap();
    let found = scan_store_privacy(&store, 1).unwrap();
    assert!(found
        .findings
        .iter()
        .any(|f| f.kind == PrivacyKind::AbsolutePath && f.key_path == "ctx.file"));
    assert!(found
        .findings
        .iter()
        .any(|f| f.kind == PrivacyKind::Ipv4 && f.key_path == "ctx.peer"));
    assert_eq!(found.count(PrivacyKind::Ipv4), 1);
    let shown = serde_json::to_string(&found).unwrap();
    assert!(!shown.contains("203.0.113.7") && !shown.contains("notes.txt"));
}
