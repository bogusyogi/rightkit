use super::*;

#[test]
fn every_event_round_trips_through_the_wire() {
    let events = [
        RuntimeEvent::SyncStarted {
            account_id: "a".into(),
        },
        RuntimeEvent::SyncCompleted {
            account_id: "a".into(),
            changed: 3,
        },
        RuntimeEvent::SyncFailed {
            account_id: "a".into(),
            error: "e".into(),
        },
        RuntimeEvent::ThreadsInvalidated,
        RuntimeEvent::NewMail {
            account_id: "a".into(),
            count: 2,
            from: "sender@example.com".into(),
            subject: "s".into(),
        },
        RuntimeEvent::SnoozeDue {
            account_id: "a".into(),
            subject: "s".into(),
        },
        RuntimeEvent::ServiceDegraded {
            service: "sync",
            error: "e".into(),
        },
        RuntimeEvent::ApprovalCreated {
            approval_id: "x".into(),
        },
        RuntimeEvent::LockChanged { locked: false },
        RuntimeEvent::SemanticModelInstallProgress {
            phase: "download".into(),
            done: 1,
            total: 2,
            file: Some("f".into()),
        },
    ];
    for e in events {
        assert_eq!(event_from_value(&event_to_value(&e)), Some(e));
    }
    assert_eq!(event_from_value(&json!({"kind": "from_the_future"})), None);
}

#[test]
fn engine_errors_round_trip_through_the_wire() {
    for e in [
        EngineError::UnknownMethod("m".into()),
        EngineError::BadParams {
            method: "m".into(),
            detail: "d".into(),
        },
        EngineError::Failed("exact text".into()),
    ] {
        assert_eq!(from_service_error(to_service_error(e.clone())), e);
    }
}
