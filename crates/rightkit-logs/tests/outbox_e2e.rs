//! Outbox on real files and real child processes: endpoint rules, quarantine, size limits,
//! dedupe receipts, writer accounting and the cross-process purge lock.

use rightkit_logs::{
    AsyncWriter, ConsentStore, EnqueueError, EventRecord, HttpTransport, JsonlStore, Level, Outbox,
    OutboxConfig, Telemetry, UploadConfig, Uploader,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "rightkit-logs-e2e-{label}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn open(dir: &Path, url: &str) -> Telemetry {
    let mut config = UploadConfig::new(url, "ExampleApp", "9.9.9");
    config.base_backoff_secs = 1;
    Telemetry::open(
        dir,
        config,
        Box::new(HttpTransport::new("rightkit-logs-e2e")),
        OutboxConfig::default(),
    )
    .expect("open telemetry")
}

#[test]
fn endpoint_must_be_https_or_loopback() {
    let dir = temp_dir("endpoint");
    let consent = ConsentStore::new(dir.join("c.json"));
    let outbox = Arc::new(Outbox::open(
        dir.join("o.json"),
        consent,
        OutboxConfig::default(),
    ));
    for bad in [
        "http://telemetry.example.com/ingest",
        "ftp://x/y",
        "",
        "http://127.0.0.1.evil.com/x",
    ] {
        let result = Uploader::new(
            outbox.clone(),
            Box::new(HttpTransport::new("e2e")),
            UploadConfig::new(bad, "a", "1"),
        );
        assert!(result.is_err(), "{bad:?} must be rejected");
    }
    for good in [
        "https://telemetry.example.com/ingest",
        "http://localhost:8080/x",
        "http://[::1]:9/x",
        "http://127.0.0.1:1/x",
    ] {
        let result = Uploader::new(
            outbox.clone(),
            Box::new(HttpTransport::new("e2e")),
            UploadConfig::new(good, "a", "1"),
        );
        assert!(result.is_ok(), "{good:?} must be accepted");
    }
}

#[test]
fn corrupt_ledger_is_quarantined_and_purge_removes_quarantine() {
    let dir = temp_dir("corrupt");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("v1").unwrap();
    let ledger = dir.join("outbox.json");
    std::fs::write(&ledger, b"{ not json \xff\xfe").unwrap();

    let outbox = Outbox::open(&ledger, consent, OutboxConfig::default());
    outbox
        .enqueue("usage", json!({"ok": true}))
        .expect("recovers from corruption");
    assert_eq!(outbox.len(), 1);
    let quarantined: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .collect();
    assert_eq!(quarantined.len(), 1);
    assert_eq!(
        std::fs::read(quarantined[0].path()).unwrap(),
        b"{ not json \xff\xfe"
    );

    outbox.purge().unwrap();
    let leftovers = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            name.to_string_lossy().contains("outbox") && name != "outbox.json.lock"
        })
        .count();
    assert_eq!(leftovers, 0, "purge removes ledger and quarantined bytes");
}

#[test]
fn oversized_event_is_refused_not_truncated() {
    let dir = temp_dir("oversize");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("v1").unwrap();
    let config = OutboxConfig {
        max_event_bytes: 1024,
        ..OutboxConfig::default()
    };
    let outbox = Outbox::open(dir.join("outbox.json"), consent, config);
    let error = outbox
        .enqueue("usage", json!({"blob": "x".repeat(4096)}))
        .unwrap_err();
    assert!(matches!(error, EnqueueError::TooLarge { .. }));
    assert!(outbox.is_empty());
}

#[test]
fn dedupe_receipt_survives_ack_and_restart_until_retired() {
    let dir = temp_dir("dedupe");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("v1").unwrap();
    let ledger = dir.join("outbox.json");
    let outbox = Outbox::open(&ledger, consent.clone(), OutboxConfig::default());

    assert!(outbox.enqueue_deduped("", "usage", json!({})).is_err());
    let first = outbox
        .enqueue_deduped("report-1", "usage", json!({"n": 1}))
        .unwrap();
    let repeat = outbox
        .enqueue_deduped("report-1", "usage", json!({"n": 2}))
        .unwrap();
    assert_eq!(
        repeat, first,
        "a repeated key returns the original acceptance"
    );
    assert_eq!(outbox.len(), 1);

    // Upload ack removes the event, never the receipt.
    outbox.acknowledge(&[first]).unwrap();
    assert_eq!(outbox.len(), 0);
    drop(outbox);

    // After a restart the receipt is still durable in the ledger.
    let outbox = Outbox::open(&ledger, consent, OutboxConfig::default());
    let after_ack = outbox
        .enqueue_deduped("report-1", "usage", json!({"n": 3}))
        .unwrap();
    assert_eq!(after_ack, first);
    assert_eq!(outbox.len(), 0, "no duplicate is stored after ack");

    assert!(outbox.retire_dedupe("report-1").unwrap());
    assert!(!outbox.retire_dedupe("report-1").unwrap());
    let fresh = outbox
        .enqueue_deduped("report-1", "usage", json!({"n": 4}))
        .unwrap();
    assert_ne!(fresh, first);
    assert_eq!(outbox.len(), 1);
}

#[test]
fn dedupe_holds_across_two_instances_sharing_one_ledger() {
    let dir = temp_dir("dedupe-instances");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("v1").unwrap();
    let ledger = dir.join("outbox.json");
    let open_instance = || {
        Arc::new(Outbox::open(
            &ledger,
            ConsentStore::new(dir.join("consent.json")),
            OutboxConfig::default(),
        ))
    };
    // Two instances are the cross-process stand-in: the sidecar file lock plus
    // reload-under-lock is what serialises them.
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let instance = open_instance();
            thread::spawn(move || {
                let mut ids = Vec::new();
                for _ in 0..8 {
                    ids.push(
                        instance
                            .enqueue_deduped("shared", "usage", json!({"x": 1}))
                            .unwrap(),
                    );
                }
                ids
            })
        })
        .collect();
    let mut all_ids: Vec<u64> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    all_ids.dedup();
    assert_eq!(all_ids.len(), 1, "every caller got the one acceptance");
    assert_eq!(open_instance().len(), 1, "exactly one event was stored");
}

#[test]
fn async_writer_never_blocks_and_accounts_for_every_event() {
    let dir = temp_dir("writer");
    let store = Arc::new(JsonlStore::new(dir.join("events.jsonl"), 0));
    let writer = Arc::new(AsyncWriter::spawn(store.clone(), 64).unwrap());
    let handles: Vec<_> = (0..4)
        .map(|t| {
            let writer = writer.clone();
            thread::spawn(move || {
                for i in 0..250 {
                    writer.append(
                        EventRecord::new(i, Level::Info, "tick").with_field("thread", json!(t)),
                    );
                }
            })
        })
        .collect();
    handles.into_iter().for_each(|h| h.join().unwrap());
    assert!(writer.flush(Duration::from_secs(10)));
    let text = std::fs::read_to_string(store.path()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    for line in &lines {
        let value: Value = serde_json::from_str(line).expect("every line is whole JSON");
        assert_eq!(value["event"], "tick");
    }
    assert_eq!(lines.len() as u64 + writer.dropped(), 1000);
}

#[test]
fn outstanding_acceptances_backpressure_instead_of_evicting_receipts() {
    let dir = temp_dir("receipt-cap");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("v1").unwrap();
    let path = dir.join("outbox.json");
    let config = OutboxConfig {
        max_events: 1,
        ..OutboxConfig::default()
    };
    let outbox = Outbox::open(&path, consent.clone(), config.clone());
    let first = outbox.enqueue_deduped("a", "crash", json!({})).unwrap();
    assert!(outbox.enqueue("usage", json!({})).is_err());
    assert_eq!(outbox.pending(10, i64::MAX)[0].id, first);
    outbox.acknowledge(&[first]).unwrap();
    let second = outbox.enqueue_deduped("b", "crash", json!({})).unwrap();
    outbox.acknowledge(&[second]).unwrap();
    assert!(outbox.enqueue_deduped("c", "crash", json!({})).is_err());
    drop(outbox);
    let outbox = Outbox::open(&path, consent, config);
    assert_eq!(
        outbox.enqueue_deduped("a", "crash", json!({})).unwrap(),
        first
    );
    assert!(outbox.is_empty());
    outbox.retire_dedupe("b").unwrap();
    let third = outbox.enqueue_deduped("c", "crash", json!({})).unwrap();
    outbox.acknowledge(&[third]).unwrap();
    assert_eq!(
        outbox.enqueue_deduped("a", "crash", json!({})).unwrap(),
        first
    );
    assert!(outbox.is_empty());
}

#[test]
fn ledger_on_disk_holds_no_secret_email_or_user_path() {
    let dir = temp_dir("ledger-redaction");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("2026-10").unwrap();
    let outbox = Outbox::open(dir.join("outbox.json"), consent, OutboxConfig::default());
    outbox
        .enqueue(
            "usage",
            json!({
                "transcript": "send the quarterly numbers to the board",
                "api_key": "hunter2-the-real-secret",
                "note": "failed for ada.lovelace@example.org reading /Users/adalovelace/Documents/private/notes.txt",
                "nested": { "clipboard": "send the quarterly numbers to the board", "count": 7 },
            }),
        )
        .expect("enqueue");
    let ledger_text = std::fs::read_to_string(outbox.path()).expect("ledger on disk");
    for forbidden in [
        "hunter2-the-real-secret",
        "ada.lovelace@example.org",
        "adalovelace",
        "send the quarterly numbers to the board",
    ] {
        assert!(
            !ledger_text.contains(forbidden),
            "ledger leaked {forbidden:?}:\n{ledger_text}"
        );
    }
    assert!(ledger_text.contains("[redacted:email]"));
    assert!(ledger_text.contains("/Users/<user>/Documents/private/notes.txt"));
    assert_eq!(outbox.len(), 1);
}

#[test]
fn revoke_purges_the_ledger_and_refuses_new_events() {
    let dir = temp_dir("revoke");
    let telemetry = open(&dir, "https://telemetry.example.com/ingest");
    telemetry.consent.grant("2026-10").unwrap();
    telemetry.outbox.enqueue("usage", json!({"k": 1})).unwrap();
    telemetry.outbox.enqueue("usage", json!({"k": 2})).unwrap();
    assert!(telemetry.outbox.path().exists());
    telemetry.revoke().unwrap();
    assert!(telemetry.outbox.is_empty());
    assert!(
        !telemetry.outbox.path().exists(),
        "ledger deleted on revoke"
    );
    assert_eq!(
        telemetry.outbox.enqueue("usage", json!({"k": 3})),
        Err(EnqueueError::NoConsent)
    );
}

fn wait_for_lock_fixture(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "lock fixture timed out: {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn child_purge_lock_waiter() {
    let Ok(dir) = std::env::var("RK_PURGE_LOCK_CHILD") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let waiter = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("outbox.json.lock"))
        .unwrap();
    std::fs::write(dir.join("opened"), b"").unwrap();
    waiter.lock().unwrap();
    std::fs::write(dir.join("acquired"), b"").unwrap();
    wait_for_lock_fixture(&dir.join("unlock"));
    waiter.unlock().unwrap();
    std::fs::write(dir.join("unlocked"), b"").unwrap();
    // Retain the exact handle that was blocked before purge.
    wait_for_lock_fixture(&dir.join("relock"));
    waiter.lock().unwrap();
    std::fs::write(dir.join("held"), b"").unwrap();
    wait_for_lock_fixture(&dir.join("release"));
}

#[test]
fn purge_keeps_blocked_process_waiter_on_same_coordination_object() {
    let dir = temp_dir("purge-lock");
    let consent = ConsentStore::new(dir.join("consent.json"));
    consent.grant("v1").unwrap();
    let outbox = Outbox::open(dir.join("outbox.json"), consent, OutboxConfig::default());
    outbox.enqueue("usage", json!({})).unwrap();
    let original = std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("outbox.json.lock"))
        .unwrap();
    original.lock().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_purge_lock_waiter", "--test-threads=1"])
        .env("RK_PURGE_LOCK_CHILD", &dir)
        .spawn()
        .unwrap();
    wait_for_lock_fixture(&dir.join("opened"));
    thread::sleep(Duration::from_millis(100));
    assert!(
        !dir.join("acquired").exists(),
        "waiter must block on original lock"
    );
    drop(original);
    wait_for_lock_fixture(&dir.join("acquired"));
    std::fs::write(dir.join("unlock"), b"").unwrap();
    wait_for_lock_fixture(&dir.join("unlocked"));
    outbox.purge().unwrap();
    std::fs::write(dir.join("relock"), b"").unwrap();
    wait_for_lock_fixture(&dir.join("held"));
    let newcomer = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("outbox.json.lock"))
        .unwrap();
    let same_lock = newcomer.try_lock().is_err();
    std::fs::write(dir.join("release"), b"").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(
        same_lock,
        "purge split the blocked waiter's coordination inode"
    );
    drop(newcomer);
}
