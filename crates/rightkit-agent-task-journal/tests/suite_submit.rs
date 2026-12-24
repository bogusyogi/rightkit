//! `suite::check_submit` picks the check of the submitted kind.

use std::cell::RefCell;

use rightkit_agent_task_contract::{act_params, relay_task, TaskEnvelope};
use rightkit_agent_task_journal::suite::{self, RouteMissing, Runs, Submit};
use rightkit_agent_task_journal::{TaskError, TaskInput};
use rightkit_job_queue::JobResult;
use serde_json::{json, Value};

#[derive(Default)]
struct Checked(RefCell<Vec<&'static str>>);

impl Checked {
    fn note(&self, name: &'static str) -> JobResult<()> {
        self.0.borrow_mut().push(name);
        Ok(())
    }
}

impl Runs for Checked {
    fn admit_run(&self) -> Result<(), TaskError> {
        Ok(())
    }
    fn storage(&self) -> Result<(Value, Value), String> {
        Ok((Value::Null, Value::Null))
    }
    fn request(&self, _: &TaskInput<'_>) -> Result<Value, TaskError> {
        Ok(Value::Null)
    }
    fn act(&self, _: &TaskInput<'_>) -> Result<Value, TaskError> {
        Ok(Value::Null)
    }
    fn ask(&self, _: &TaskInput<'_>) -> Result<Value, TaskError> {
        Ok(Value::Null)
    }
    fn engine(&self, _: &TaskInput<'_>) -> Result<Value, TaskError> {
        Ok(Value::Null)
    }
    fn relay(&self, _: &TaskInput<'_>) -> Result<Value, TaskError> {
        Ok(Value::Null)
    }
    fn check_request(&self, _: &Submit<'_>) -> JobResult<()> {
        self.note("request")
    }
    fn check_act(&self, _: &Submit<'_>) -> JobResult<()> {
        self.note("act")
    }
    fn check_ask(&self, _: &Submit<'_>) -> JobResult<()> {
        self.note("ask")
    }
    fn check_engine(&self, _: &Submit<'_>) -> JobResult<()> {
        self.note("engine")
    }
    fn check_relay(&self, _: &Submit<'_>) -> JobResult<()> {
        self.note("relay")
    }
    fn route_missing(&self, _: RouteMissing) -> String {
        String::new()
    }
}

fn envelope() -> TaskEnvelope {
    serde_json::from_value(json!({
        "schema_version": rightkit_agent_task_contract::task::TASK_ENVELOPE_SCHEMA_VERSION,
        "task_id": "",
        "kind": "note",
        "conversation_id": "c",
        "utterance": { "schema_version": 1, "utterance_id": "u", "generation": 1 },
        "origin": { "schema_version": 2, "kind": "owner", "subject": "owner", "connection": null },
        "context_refs": [],
        "authority": null,
        "intent": {
            "schema_version": 1,
            "source": { "kind": "direct", "chat": "c", "device": "d", "message_id": "m", "quote": "q" },
        },
        "target_device": { "schema_version": 1, "device_id": "d", "platform": "mac", "display_name": null },
        "idempotency_key": "k",
        "deadline_ms": null,
        "policy_ref": "p",
        "owner_epoch": 0,
        "status": "accepted",
        "checkpoint_ref": null,
        "output_refs": [],
    }))
    .expect("envelope")
}

#[test]
fn each_kind_runs_its_own_check_and_another_kind_passes() {
    let checked = Checked::default();
    let envelope = envelope();
    let params = json!({});
    let submit = Submit {
        params: &params,
        envelope: &envelope,
        local_device: None,
    };
    for kind in [
        suite::REQUEST_KIND,
        act_params::ACT_KIND,
        act_params::ASK_KIND,
        act_params::ENGINE_KIND,
        relay_task::RELAY_KIND,
        suite::SNAPSHOT_KIND,
    ] {
        assert!(suite::check_submit(&checked, kind, &submit).is_ok());
    }
    assert_eq!(
        *checked.0.borrow(),
        ["request", "act", "ask", "engine", "relay"]
    );
}
