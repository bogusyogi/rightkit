//! Negative test for the admission gate, through the public API only: a denied approval runs
//! nothing, starts nothing and settles nothing.

use rightkit_agent_tools::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct Probe {
    spec: ToolSpec,
    calls: Arc<AtomicUsize>,
}

impl Tool for Probe {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }
    /// The inner verb, as `<app>.command` carries one: the `name` argument.
    fn subject(&self, args: &Value) -> Option<String> {
        args["name"].as_str().map(str::to_string)
    }
    fn call(&self, _ctx: &CallCtx, args: Value) -> Result<Value, ToolError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(args)
    }
}

fn probe(name: &str, calls: &Arc<AtomicUsize>) -> Arc<dyn Tool> {
    Arc::new(Probe {
        spec: ToolSpec::new(
            name,
            "probe",
            Effect::Act,
            json!({"type": "object", "properties": {"name": {"type": "string"}}}),
        ),
        calls: calls.clone(),
    })
}

/// Allows observation, denies everything else, and counts what reached it.
#[derive(Default)]
struct ObserveOnly {
    approvals: AtomicUsize,
    settles: AtomicUsize,
}

impl ToolAdmission for ObserveOnly {
    fn approve(&self, req: &ToolRequest) -> Verdict {
        self.approvals.fetch_add(1, Ordering::SeqCst);
        match req.effect {
            Effect::Observe => Verdict::Allow,
            _ => Verdict::Deny("not approved".into()),
        }
    }
    fn settle(&self, _req: &ToolRequest, _ok: bool, _error_code: Option<&str>) {
        self.settles.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn a_denied_approval_never_runs_starts_or_settles() {
    let calls = Arc::new(AtomicUsize::new(0));
    let journal = MemoryJournal::new();
    let hook = Arc::new(ObserveOnly::default());
    let mut tb = Toolbox::new();
    tb.register(probe("sample.act", &calls)).unwrap();
    tb.allow("tester", ["sample.*"]);
    tb.add_journal(journal.clone());
    tb.set_admission(hook.clone());

    let err = tb
        .call(&Caller::new("tester"), "sample.act", json!({}))
        .unwrap_err();
    assert_eq!(err.code, ERR_DENIED);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(hook.approvals.load(Ordering::SeqCst), 1);
    assert_eq!(hook.settles.load(Ordering::SeqCst), 0);
    assert_eq!(tb.metrics().denied, 1);
    let events = journal.events();
    assert!(!events
        .iter()
        .any(|e| matches!(e, ToolEvent::Started { .. })));
    assert!(events.iter().any(|e| matches!(
        e,
        ToolEvent::Denied {
            by: DeniedBy::Admission,
            ..
        }
    )));
}
