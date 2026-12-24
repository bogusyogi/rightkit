//! Two requests may replay the same queued event batch; the slower one must not report a failure.
use rightkit_memory_store::context_telemetry::{
    append_context_events_on, ContextEvent, ContextEventBatch,
};
use rightkit_memory_store::MemDb;
use std::time::Duration;

fn event() -> ContextEvent {
    let digest = "a".repeat(32);
    ContextEvent {
        schema_version: 1,
        event_id: format!("event-{digest}-exposed"),
        ts: "2026-01-15T00:00:00Z".into(),
        installation_id: "123e4567-e89b-42d3-a456-426614174000".into(),
        service_instance_id: "svc-11111111111111111111111111111111".into(),
        workspace_id: "ws.22222222222222222222222222222222".into(),
        client: "codex".into(),
        client_version: None,
        producer: "policy".into(),
        producer_version: None,
        session_id: format!("session-{digest}"),
        turn_id: Some(format!("turn-{digest}")),
        trace_id: format!("trace-{digest}"),
        span_id: format!("span-{digest}"),
        parent_span_id: None,
        artifact_family: "context".into(),
        provider: "policy".into(),
        provider_version: None,
        release_generation: None,
        phase: "policy.exposed".into(),
        operation: "policy.exposed".into(),
        status: "success".into(),
        reason_code: None,
        scope_id: None,
        artifact_id: None,
        artifact_sha256: None,
        traffic_class: "production".into(),
        policy_version: Some("policy-v1".into()),
        policy_activation_sha256: Some("b".repeat(64)),
        cohort: Some("candidate".into()),
        task_class: Some("code".into()),
        source_generation: None,
        duration_ms: None,
        quantity: Some(1),
        token_count: None,
        char_count: None,
        meta: None,
        measurements: Vec::new(),
        links: Vec::new(),
    }
}

#[test]
fn a_batch_another_request_acknowledged_first_is_not_an_error() {
    let folder = std::env::temp_dir().join(format!(
        "rightkit-memory-store-outbox-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let db = MemDb::open(folder.join("memory.db")).unwrap();
    let batch = ContextEventBatch {
        events: vec![event()],
    };
    append_context_events_on(&db.lock(), &batch).unwrap();

    // Held here, the event database stops the flush between its read and its delete.
    let events = db.lock_events();
    let flush = {
        let db = db.clone();
        std::thread::spawn(move || db.flush_context_event_outbox())
    };
    std::thread::sleep(Duration::from_millis(300));
    let acknowledged = db
        .lock()
        .execute("DELETE FROM membrane_event_outbox", [])
        .unwrap();
    assert_eq!(acknowledged, 1, "the batch was queued");
    drop(events);
    assert_eq!(flush.join().unwrap().unwrap(), 0);
    drop(db);
    let _ = std::fs::remove_dir_all(&folder);
}
