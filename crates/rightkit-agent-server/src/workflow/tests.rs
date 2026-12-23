//! Cross-module tests for the workflow harness: the supervisor and the recovery worker over the
//! durable storage layer.

use super::restart::RecoveryOutcome;
use super::*;
use crate::api::SharedStorage;
use rightkit_agent_engine_storage::{
    JournalAppend, ProjectionUpdate, Storage, WorkflowJournalWriter, WorkflowRepository,
};
use rightkit_workflow::control_plane::prelude::TestClock;

const NOW_MS: i64 = 1_700_000_000_000;

fn seed_run(conn: &rightkit_db::rusqlite::Connection, run_id: &str, phase: &str) {
    conn.execute(
        "INSERT INTO workflow_runs(
            id, workflow_id, workflow_version_id,
            lifecycle_phase, lifecycle_revision,
            initiated_by_kind, input_json, started_at, runs_root_durable
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rightkit_db::rusqlite::params![
            run_id,
            "wfd-test",
            "wfv-test",
            phase,
            0_i64,
            "manual",
            "{}",
            "2026-08-07T00:00:00Z",
            1_i64,
        ],
    )
    .expect("seed workflow_runs row");
}

fn seed_version(conn: &rightkit_db::rusqlite::Connection) {
    let plan_json = r#"{"entry_node":"n1","nodes":[],"effective_capabilities":[]}"#;
    conn.execute(
        "INSERT INTO workflow_versions(
            id, workflow_id, version_number, content_hash,
            definition_json, compiled_plan_json, publication_state,
            created_at, published_at, created_by, notes
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        rightkit_db::rusqlite::params![
            "wfv-test",
            "wfd-test",
            1_i64,
            "sha256:test",
            "{}",
            plan_json,
            "published",
            "2026-08-07T00:00:00Z",
            Some("2026-08-07T00:00:00Z"),
            "system",
            "",
        ],
    )
    .expect("seed workflow_versions row");
}

fn append_journal_events(conn: &rightkit_db::rusqlite::Connection, run_id: &str, kinds: &[&str]) {
    let writer = WorkflowJournalWriter::new(conn);
    for &event_kind in kinds {
        writer
            .append_with_projection(
                &JournalAppend {
                    run_id,
                    event_kind,
                    node_id: None,
                    payload_json: "{}",
                    created_at: "2026-08-07T00:00:01Z",
                },
                &ProjectionUpdate {
                    run_id,
                    ..Default::default()
                },
            )
            .expect("append journal event");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn rehydrate_resumes_a_suspended_run_after_its_journal() {
    let storage = SharedStorage::new(Storage::open_in_memory().expect("memory"));
    {
        let guard = storage.try_lock().expect("storage lock");
        seed_version(guard.conn());
        seed_run(guard.conn(), "wfr_recovery", "suspended");
        append_journal_events(guard.conn(), "wfr_recovery", &["admit", "start", "pause"]);
    }
    let clock: Arc<dyn Clock> = Arc::new(TestClock::new(NOW_MS));
    let worker = RecoveryWorker::new(storage.clone(), clock);

    let outcome = worker.rehydrate().await.expect("rehydrate");
    assert_eq!(
        outcome,
        RecoveryOutcome::Rehydrated {
            run_ids: vec!["wfr_recovery".to_string()]
        }
    );

    let guard = storage.try_lock().expect("storage lock");
    let repo = WorkflowRepository::new(guard.conn());
    let journal = repo.replay_journal("wfr_recovery").expect("journal");
    assert_eq!(journal.len(), 4);
    assert_eq!(journal[3].event_kind, "resume");
    let run = repo
        .find_run("wfr_recovery")
        .expect("find run")
        .expect("present");
    assert_eq!(run.lifecycle_phase, "running");
    assert_eq!(run.lifecycle_revision, 4);
}

#[tokio::test(flavor = "current_thread")]
async fn claim_ready_skips_runs_with_an_unexpired_lease() {
    let storage = SharedStorage::new(Storage::open_in_memory().expect("memory"));
    {
        let guard = storage.try_lock().expect("storage lock");
        seed_version(guard.conn());
        seed_run(guard.conn(), "wfr_lease", "running");
    }
    let clock: Arc<dyn Clock> = Arc::new(TestClock::new(NOW_MS));
    let supervisor = RunSupervisor::new(storage.clone(), FeatureGate::from_bool(true), clock);
    let ttl = SupervisorLeaseTtl {
        initial_secs: 30,
        renewal_secs: 15,
    };

    let first = supervisor.claim_ready(ttl).await.expect("first tick");
    let claimed: Vec<&str> = first.iter().map(|claim| claim.run_id.as_str()).collect();
    assert_eq!(claimed, ["wfr_lease"]);

    let second = supervisor.claim_ready(ttl).await.expect("second tick");
    assert!(
        second.is_empty(),
        "a leased run was claimed again: {second:?}"
    );

    let guard = storage.try_lock().expect("storage lock");
    let lease = WorkflowRepository::new(guard.conn())
        .find_run_lease("wfr_lease")
        .expect("find lease")
        .expect("the lease survives the second tick");
    assert_eq!(lease.lease_fence, first[0].lease_fence);
}
