use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct RecordingSink {
    events: Mutex<Vec<RuntimeEvent>>,
}

impl EventSink for RecordingSink {
    fn emit(&self, event: RuntimeEvent) {
        self.events.lock().unwrap().push(event);
    }
}

#[test]
fn lock_contention_is_reported_once_per_episode() {
    let svc = SyncService::with_repos(None);
    let sink = Arc::new(RecordingSink::default());
    svc.set_event_sink(sink.clone());
    let degraded = || {
        sink.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, RuntimeEvent::ServiceDegraded { service, .. } if *service == "sync"))
            .count()
    };
    svc.emit_lock_budget_degraded();
    svc.emit_lock_budget_degraded();
    assert_eq!(degraded(), 1);
    svc.clear_lock_budget_degraded();
    svc.emit_lock_budget_degraded();
    assert_eq!(degraded(), 2);
}

#[test]
fn record_success_clears_error_and_stamps_time() {
    let svc = SyncService::with_repos(None);
    svc.record_failure("transient");
    assert_eq!(svc.health_snapshot().phase, "degraded");
    svc.record_success();
    let h = svc.health_snapshot();
    assert!(h.last_success_ms.is_some());
    assert!(h.last_error.is_none());
    assert!(h.last_error_ms.is_none());
    assert_eq!(h.phase, "running");
}
