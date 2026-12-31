use std::sync::Arc;

use rightkit_agent_server_session::context_fold::{FoldError, FoldRequest};
use rightkit_agent_server_session::side_question::SideQuestionError;
use rightkit_agent_server_state::session_release;

use crate::api::{lock_recover, DaemonState, SharedStorage};
use crate::live_commands::{session_fold_archive_dir, ContextFoldCommand};
use crate::scratch_state::scratch_daemon;
use tokio::sync::mpsc;

fn request() -> FoldRequest {
    FoldRequest {
        subtask_id: "subtask".into(),
        start_marker: "start".into(),
        end_marker: "end".into(),
        summary: "summary".into(),
    }
}

fn with_fold_channel(
    state: &DaemonState,
    id: &str,
    sender: Option<mpsc::Sender<ContextFoldCommand>>,
) {
    let root = std::env::temp_dir();
    drop(state.create_session(id, None, &root.to_string_lossy(), "fold", None));
    let mut session = lock_recover(&state.sessions, "sessions")
        .remove(id)
        .expect("created session");
    Arc::get_mut(&mut session)
        .expect("sole owner")
        .context_fold_tx = sender;
    lock_recover(&state.sessions, "sessions").insert(id.to_string(), session);
}

#[tokio::test]
async fn fold_of_a_missing_session_is_missing_session() {
    let reader = scratch_daemon().session_reader();
    assert!(matches!(
        reader.fold("fold-absent", request()).await,
        Err(FoldError::MissingSession)
    ));
    assert!(matches!(
        reader.read_fold("fold-absent", &"0".repeat(64)).await,
        Err(FoldError::MissingSession)
    ));
}

#[tokio::test]
async fn side_question_to_a_missing_session_is_missing_session() {
    let reader = scratch_daemon().session_reader();
    assert!(matches!(
        reader.side_question("side-absent", "why?").await,
        Err(SideQuestionError::MissingSession)
    ));
}

#[tokio::test]
async fn side_question_on_a_dropped_channel_is_closed_channel() {
    let state = scratch_daemon();
    let (sender, receiver) = mpsc::channel(1);
    drop(receiver);
    let root = std::env::temp_dir();
    drop(state.create_session("side-closed", None, &root.to_string_lossy(), "side", None));
    let mut session = lock_recover(&state.sessions, "sessions")
        .remove("side-closed")
        .expect("created session");
    Arc::get_mut(&mut session)
        .expect("sole owner")
        .side_question_tx = Some(sender);
    lock_recover(&state.sessions, "sessions").insert("side-closed".to_string(), session);
    assert!(matches!(
        state
            .session_reader()
            .side_question("side-closed", "why?")
            .await,
        Err(SideQuestionError::ClosedChannel)
    ));
}

#[tokio::test]
async fn fold_without_a_channel_is_no_channel() {
    let state = scratch_daemon();
    with_fold_channel(&state, "fold-no-channel", None);
    assert!(matches!(
        state
            .session_reader()
            .fold("fold-no-channel", request())
            .await,
        Err(FoldError::NoChannel)
    ));
}

#[tokio::test]
async fn fold_on_a_dropped_channel_is_closed_channel() {
    let state = scratch_daemon();
    let (sender, receiver) = mpsc::channel(1);
    drop(receiver);
    with_fold_channel(&state, "fold-closed", Some(sender));
    assert!(matches!(
        state.session_reader().fold("fold-closed", request()).await,
        Err(FoldError::ClosedChannel)
    ));
}

#[tokio::test]
async fn fold_nobody_answers_times_out_after_thirty_seconds() {
    let state = scratch_daemon();
    let (sender, _receiver) = mpsc::channel(1);
    with_fold_channel(&state, "fold-timeout", Some(sender));
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    assert!(matches!(
        state.session_reader().fold("fold-timeout", request()).await,
        Err(FoldError::Timeout)
    ));
    assert!(started.elapsed() >= std::time::Duration::from_secs(30));
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_is_read_after_the_session_was_evicted() {
    let id = "fold-evicted";
    let dir = tempfile::tempdir().expect("database folder");
    let storage = SharedStorage::new(
        rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage"),
    );
    let mut state = scratch_daemon().with_storage(storage.clone());
    state.database_path = dir.path().join("state.db").to_string_lossy().into_owned();
    drop(state.create_session(id, None, &dir.path().to_string_lossy(), "fold", None));

    let mut transcript = rightkit_agent_engine_core::Transcript::default();
    transcript.push_user("folded away");
    let archive_dir = session_fold_archive_dir(&state.database_path, id).expect("archive dir");
    let folded = rightkit_agent_engine_core::FoldStore::new()
        .with_dir(archive_dir)
        .archive(transcript.messages(), "summary".into())
        .expect("archive");

    // The row is written by a spawned task, and a session sleeps only once it is stored.
    let mut evicted = false;
    for _ in 0..500 {
        let stored = storage
            .lock()
            .await
            .get_session(id)
            .ok()
            .flatten()
            .is_some();
        if stored && session_release::put_to_sleep(&state, &[id.to_string()]).is_ok() {
            evicted = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(evicted, "the session was not evicted");
    assert!(state.get_session(id).is_none());

    let messages = state
        .session_reader()
        .read_fold(id, &folded.ref_id)
        .await
        .expect("archive of a stored session");
    assert_eq!(messages.len(), 1);
}
