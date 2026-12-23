//! `ui.lock_status`, agent files, status reads, AI settings and bulk labels. Fakes only: temp
//! databases, a temp data folder, no credential store, no network.

use super::*;
use crate::test_support::{engine_ctx, locked_label, open_db};
use rightkit_app_lock::{AppLockRuntime, AppLockState, AppLockStatus};
use serde_json::json;

/// An engine whose data folder is the returned temp folder. `open` gives it a database.
fn engine(open: bool, lock: AppLockRuntime) -> (tempfile::TempDir, InProcess) {
    let (dir, conn, _) = open_db();
    crate::agent::migrate_grants(&conn);
    let mut ctx = engine_ctx(lock, open.then_some(conn));
    ctx.data_dir = dir.path().to_path_buf();
    (dir, InProcess::shared(Arc::new(ctx)))
}

fn open_engine() -> (tempfile::TempDir, InProcess) {
    engine(true, AppLockRuntime::disabled())
}

fn locked_engine() -> (tempfile::TempDir, InProcess) {
    engine(false, AppLockRuntime::locked(None))
}

fn message(e: Result<Value, EngineError>) -> String {
    e.unwrap_err().into_message()
}

/// The shell's lock screen reads this: it answers while locked, without a database handle.
#[test]
fn lock_status_answers_from_the_engine_runtime_while_locked_and_unlocked() {
    let read = |e: &InProcess| -> AppLockStatus {
        serde_json::from_value(e.call("ui.lock_status", json!({})).unwrap()).unwrap()
    };
    let (_dir, locked) = locked_engine();
    let s = read(&locked);
    assert!(s.enabled);
    assert_eq!(s.state, AppLockState::Locked);

    let (_dir, unlocked) = engine(true, AppLockRuntime::unlocked());
    assert_eq!(read(&unlocked).state, AppLockState::Unlocked);
}

#[test]
fn clear_exports_works_on_the_data_folder_the_engine_was_given() {
    let (dir, e) = locked_engine();
    let agent = dir.path().join("agent-exports").join("ag1");
    std::fs::create_dir_all(&agent).unwrap();
    let file = agent.join("attachment-1.txt");
    std::fs::write(&file, b"x").unwrap();
    // The export folder is not a database action: it works while locked, as it always did.
    let removed = e.call("agents.clear_exports", json!({})).unwrap();
    assert!(removed.as_u64().unwrap() >= 1, "{removed}");
    assert!(!file.exists());
}

#[test]
fn import_file_is_refused_while_locked_or_unpaired_and_creates_no_folder() {
    let params = json!({"agent_id": "nobody", "name": "a.txt", "data_b64": "eA=="});

    let (dir, locked) = locked_engine();
    assert_eq!(
        message(locked.call("agents.import_file", params.clone())),
        locked_label()
    );
    assert!(!dir.path().join("agent-exports").exists());

    let (dir, open) = open_engine();
    assert_eq!(
        message(open.call("agents.import_file", params)),
        "That agent is not paired or has been revoked."
    );
    assert!(!dir.path().join("agent-exports").exists());
}

#[test]
fn the_status_probes_never_wait_and_report_the_locked_state() {
    let (_dir, locked) = locked_engine();
    assert_eq!(
        locked.call("db.writer_busy", json!({})).unwrap(),
        json!(true)
    );
    let health = locked.call("db.health", json!({})).unwrap();
    assert_eq!(health["ok"], json!(false));
    assert_eq!(health["error"], json!(locked_label()));
    let parts = locked.call("runtime.health", json!({})).unwrap();
    for key in ["db", "sync", "outbox"] {
        assert!(parts.get(key).is_some(), "{key} missing: {parts}");
    }
    assert_eq!(parts["db"]["status"], json!("idle"));

    let (_dir, open) = open_engine();
    assert_eq!(
        open.call("db.writer_busy", json!({})).unwrap(),
        json!(false)
    );
    let health = open.call("db.health", json!({})).unwrap();
    assert_eq!(health["ok"], json!(true));
    assert!(health["tables"].as_i64().unwrap() > 0);
}

#[test]
fn the_archive_controls_flip_the_setting_the_progress_read_reports() {
    let (_dir, e) = open_engine();
    let p = json!({"account_id": "a@example.com"});
    let active = || e.call("archive.progress", p.clone()).unwrap()["active"].clone();
    assert_eq!(active(), json!(false));
    e.call("archive.start_download_all", p.clone()).unwrap();
    assert_eq!(active(), json!(true));
    e.call("archive.cancel_download_all", p.clone()).unwrap();
    assert_eq!(active(), json!(false));
    let n = e
        .call(
            "archive.folder_count",
            json!({"label": "DRAFT", "account_id": null}),
        )
        .unwrap();
    assert_eq!(n, json!(0));
}

#[test]
fn ai_settings_refuse_an_unsafe_url_before_writing() {
    let (_dir, e) = open_engine();
    let set = |url: &str| e.call("ai.set_config", json!({"base_url": url, "model": "m"}));
    assert_eq!(
        message(set("http://api.example.com")),
        "AI base URL must start with https://"
    );
    assert!(message(set("https://10.0.0.5/v1")).contains("is not allowed"));
    let stored = e
        .ctx
        .write(|c| crate::db::get_setting(c, "ai_base_url"))
        .unwrap();
    assert_eq!(stored, None);
    set("https://api.example.com/v1").unwrap();
}

#[test]
fn bulk_actions_refuse_an_unknown_action_and_ignore_an_empty_selection() {
    let (_dir, e) = open_engine();
    assert_eq!(
        message(e.call("mail.bulk_action", json!({"refs": [], "action": "shred"}))),
        "unknown bulk action: shred"
    );
    e.call("mail.bulk_action", json!({"refs": [], "action": "archive"}))
        .unwrap();
    e.call(
        "mail.relabel",
        json!({"refs": [], "add_labels": ["x"], "remove_labels": []}),
    )
    .unwrap();
}
