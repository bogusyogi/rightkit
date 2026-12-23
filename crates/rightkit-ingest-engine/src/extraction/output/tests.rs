use super::*;
use rightkit_ingest_protocol::{JobInfo, Kind, Stage};
use rightkit_library::{HistoryRecord, Store};

#[test]
fn the_history_store_opens_at_the_shared_db_path() {
    let dir = tempfile::tempdir().unwrap();
    assert!(open_history_store(dir.path()).is_some());
    assert!(crate::history::db_path_in(dir.path()).exists());
}

#[test]
fn rollback_gated_persist_drops_the_row_and_only_this_jobs_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&crate::history::db_path_in(dir.path())).unwrap();
    let job = JobInfo {
        id: "job-gated".to_string(),
        input: "https://example.test/a".to_string(),
        kind: Kind::VideoUrl,
        stage: Stage::Queued,
        pct: 0,
        title: None,
        error: None,
        error_kind: None,
        needs_auth: None,
        media: None,
        attach_to: None,
        prepared: None,
    };
    store
        .upsert(&HistoryRecord {
            id: job.id.clone(),
            url: "https://example.test/a".to_string(),
            kind: "audio".to_string(),
            title: None,
            lang: None,
            duration_s: None,
            created_at: "1".to_string(),
            txt_path: None,
            md_path: None,
            srt_path: None,
            slide_dir: None,
            tags: None,
            snippet: None,
            media_path: None,
            media_meta: None,
            media_action: None,
            srt_text: None,
            truncated_at_s: None,
        })
        .unwrap();
    let ours = dir.path().join("a [job-gated].txt");
    let users = dir.path().join("keep.txt");
    std::fs::write(&ours, "x").unwrap();
    std::fs::write(&users, "y").unwrap();
    rollback_gated_persist(
        &store,
        &job,
        &[("txt", ours.as_path()), ("txt", users.as_path())],
    );
    assert!(store.get("job-gated").unwrap().is_none());
    assert!(!ours.exists());
    assert!(users.exists());
}

#[test]
fn an_unopenable_store_yields_none_instead_of_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    // A directory squatting on the db path cannot be opened as a database.
    std::fs::create_dir_all(crate::history::db_path_in(dir.path())).unwrap();
    assert!(open_history_store(dir.path()).is_none());
}

#[test]
fn titles_are_cut_to_one_length_everywhere() {
    let long = "x".repeat(PERSISTED_TITLE_CHARS + 30);
    assert_eq!(
        persisted_title(Some(&long)).unwrap().chars().count(),
        PERSISTED_TITLE_CHARS
    );
    assert_eq!(persisted_title(Some("short")).as_deref(), Some("short"));
    assert_eq!(persisted_title(None), None);
}
