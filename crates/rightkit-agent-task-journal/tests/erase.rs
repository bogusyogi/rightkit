//! `Journal::erase` over a real journal file in a temporary folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_agent_task_journal::{
    Journal, JournalHost, KindFacts, Lane, LinkEntry, LinkSubmit, LogLevel, TaskError, TaskInput,
};
use rightkit_job_queue::rusqlite::{params, Connection};
use rightkit_job_queue::JobResult;
use serde_json::{json, Value};

const SECRET: &str = "words-of-the-owner";

struct Host;

impl Host {
    const NOTE: KindFacts = KindFacts {
        name: "note",
        read_only: true,
        effect_free: true,
        audited: false,
        beats: false,
        needs_device: false,
        lane: Lane::General,
        route: None,
        background_wait_secs: None,
    };
}

impl JournalHost for Host {
    fn log(&self, _: LogLevel, _: &str, _: Value) {}
    fn emit(&self, _: &str, _: Value) {}
    fn kind(&self, name: &str) -> Option<KindFacts> {
        (name == Self::NOTE.name).then_some(Self::NOTE)
    }
    fn kinds(&self) -> Vec<KindFacts> {
        vec![Self::NOTE]
    }
    fn check_submit(&self, _: &str, _: &Value, _: &TaskEnvelope, _: Option<&str>) -> JobResult<()> {
        Ok(())
    }
    fn lost_run_is_clean(&self, _: &str, _: &str) -> bool {
        true
    }
}

fn run(_: &TaskInput<'_>) -> Result<Value, TaskError> {
    Ok(Value::Null)
}

fn open(path: &Path) -> Arc<Journal> {
    Journal::open(path, Arc::new(Host), Arc::new(run), None).expect("open")
}

fn task(key: &str) -> Value {
    json!({
        "schema_version": rightkit_agent_task_contract::task::TASK_ENVELOPE_SCHEMA_VERSION,
        "task_id": "",
        "kind": "note",
        "conversation_id": "c",
        "utterance": { "schema_version": 1, "utterance_id": key, "generation": 1 },
        "origin": { "schema_version": 2, "kind": "owner", "subject": "owner", "connection": null },
        "context_refs": [],
        "authority": null,
        "intent": {
            "schema_version": 1,
            "source": { "kind": "direct", "chat": "c", "device": "d", "message_id": "m", "quote": SECRET },
        },
        "target_device": { "schema_version": 1, "device_id": "d", "platform": "mac", "display_name": null },
        "idempotency_key": key,
        "deadline_ms": null,
        "policy_ref": "p",
        "owner_epoch": 0,
        "status": "accepted",
        "checkpoint_ref": null,
        "output_refs": [],
        "params": { "text": SECRET },
    })
}

/// The files of the journal that hold the secret.
fn holding(dir: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    files
        .filter(|path| {
            let bytes = std::fs::read(path).unwrap();
            bytes
                .windows(SECRET.len())
                .any(|part| part == SECRET.as_bytes())
        })
        .collect()
}

#[test]
fn erase_leaves_nothing_in_the_files_of_an_open_journal_and_it_keeps_working() {
    let dir = std::env::temp_dir().join(format!("journal-erase-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("tasks.db");
    let journal = open(&path);
    let id = journal.submit(&task(SECRET)).unwrap()["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    let beside = Connection::open(&path).unwrap();
    let body = json!({ "text": SECRET }).to_string();
    beside
        .execute(
            "INSERT INTO pulse_records (collection, record_id, version, change_seq, record_schema, body, created_at_ms, updated_at_ms) \
             VALUES ('message', 'm1', 1, 1, 1, ?1, 1, 1)",
            params![body],
        )
        .unwrap();
    drop(beside);
    drop(journal);
    // The second opening writes SQLite's statistics, which hold samples of the ids.
    let journal = open(&path);
    assert!(!holding(&dir).is_empty());
    let epoch = journal.owner_epoch();

    journal.erase().unwrap();
    assert_eq!(holding(&dir), Vec::<PathBuf>::new());
    assert_eq!(journal.status(&id).unwrap_err().code, "task_not_found");
    let beside = Connection::open(&path).unwrap();
    let records: i64 = beside
        .query_row("SELECT COUNT(*) FROM pulse_records", [], |row| row.get(0))
        .unwrap();
    assert_eq!(records, 0, "no tombstone either, sync would carry it");
    drop(beside);

    journal.erase().unwrap();
    // The same key is a new task: the journal does not remember the erased one.
    let again = journal.submit(&task(SECRET)).unwrap();
    assert_ne!(again["task_id"], id.as_str());
    drop(journal);
    assert_eq!(open(&path).owner_epoch(), epoch + 1);
    let _ = std::fs::remove_dir_all(&dir);
}

fn link(request_id: &str, expires_at_ms: u64) -> LinkEntry {
    LinkEntry {
        request_id: request_id.into(),
        device_id: "phone".into(),
        pairing_id: "pair".into(),
        body_sha256: [7; 32],
        issued_at_ms: 1,
        expires_at_ms,
    }
}

#[test]
fn a_link_request_that_is_delivered_again_after_the_erase_does_not_run_a_second_time() {
    let dir = std::env::temp_dir().join(format!("journal-erase-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let journal = open(&dir.join("tasks.db"));
    let alive = link("alive", i64::MAX as u64);
    let expired = link("expired", 1);
    for (key, entry) in [("one", &alive), ("two", &expired)] {
        let accepted = journal.submit_linked(&task(key), entry).unwrap();
        assert!(matches!(accepted, LinkSubmit::Accepted(_)));
    }

    journal.erase().unwrap();
    let again = journal.submit_linked(&task("one"), &alive);
    assert_eq!(again.unwrap_err().code, "task_not_found");
    assert!(journal.link_row("alive").unwrap().is_some());
    assert!(journal.link_row("expired").unwrap().is_none());
    drop(journal);
    let _ = std::fs::remove_dir_all(&dir);
}
