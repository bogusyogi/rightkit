//! The agent service as the core hosts it, on a private suite.

use std::sync::Arc;

use rightkit_app_lock::AppLockRuntime;
use rightkit_daemon::{Client, ClientConfig, ConnectError, Suite, ERROR_NOT_ALLOWED};
use serde_json::json;

use super::CoreAgentAccess;
use crate::agent::service::{self, AccessProvider, ServiceHandler};
use crate::core_ipc::rig_tests::{expecting_this_binary, Recorder};
use crate::core_ipc::wire;
use crate::engine_api::{approvals, StateProvider};
use crate::host::host;
use crate::runtime::events::RuntimeEvent;
use crate::test_support::app_state;
use crate::AppState;

struct State(AppState);

impl StateProvider for State {
    fn app_state(&self) -> &AppState {
        &self.0
    }
}

fn access(sink: Arc<Recorder>) -> CoreAgentAccess {
    let state = app_state(AppLockRuntime::unlocked(), None, "");
    CoreAgentAccess::new(Arc::new(State(state)), sink)
}

#[test]
fn an_agent_created_approval_reaches_the_shell_as_an_id_only_event() {
    let seen = Arc::new(Recorder::default());
    access(seen.clone()).approval_created("ap-7");
    let event = RuntimeEvent::ApprovalCreated {
        approval_id: "ap-7".into(),
    };
    assert_eq!(*seen.0.lock().unwrap(), vec![event.clone()]);
    // The kind and the id: the wire form carries nothing else.
    let wire_form = wire::event_to_value(&event);
    assert_eq!(wire_form.as_object().map(|o| o.len()), Some(2));
}

#[test]
fn the_agent_service_gives_no_data_without_a_key_and_has_no_approval_method() {
    let access = access(Arc::new(Recorder::default()));
    // A private suite: a test must never publish into the per-user one.
    let suite = Suite::per_run_temp("rkmail-agent").expect("private suite");
    let _hosted = service::host_agent(&suite, Arc::new(ServiceHandler::new(access)))
        .expect("host the agent service");
    let services = &host().services;
    let config =
        ClientConfig::new(services.agent_service, services.agent_caller).suite(suite.clone());
    let client = Client::connect_expecting(&config, &expecting_this_binary())
        .map_err(ConnectError::into_service_error)
        .expect("the agent client connects");
    let reply = client
        .call("accounts", json!({"params": {}}))
        .expect("the service replies with the gate's JSON");
    assert!(reply.get("error").is_some(), "{reply}");
    assert!(reply.get("accounts").is_none(), "{reply}");
    let denied = client
        .call(
            approvals::APPROVE,
            json!({"key": "k", "params": {"id": "ap-1", "content_hash": "h"}}),
        )
        .expect_err("the agent service has no approval method");
    assert_eq!(denied.code, ERROR_NOT_ALLOWED, "{denied:?}");
}
