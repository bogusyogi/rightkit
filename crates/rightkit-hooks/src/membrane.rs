//! Membrane's hook wire types: the module status, dispatch result and host response that the
//! shipped `membrane.hook.status` JSON and HookHost responses carry.
//!
//! `rightkit-context-protocol` defines them once; they are named here with [`EventKind`].
//! These are data shapes only. Membrane's module bodies, normalization and transport stay with
//! Membrane; this module lets a consumer read and write the same JSON. Event names use
//! [`EventKind`], whose serde form is the host event name, so the strings match Membrane's
//! `HookEvent` exactly. Membrane's `HookInputEnvelopeV1` is not repeated here: [`HookEvent`]
//! already normalizes the same fields.
//!
//! [`HookHostResponseV1`] serializes `hookSpecificOutput` only for events whose host schema takes
//! it, and emits `decision` and `reason` only on `Stop`. Emitting an unsupported variant makes
//! Claude reject the whole response, so this follows Membrane's projection exactly.
//!
//! [`HookEvent`]: crate::event::HookEvent

use crate::event::EventKind;
use rightkit_context_protocol as protocol;

pub use protocol::{
    aggregate_hook_status, project_hook_host_response, HookEventName, HookHostDecision,
    HookInvocationStatus, HookModuleId, HookModuleOutputV1, HookModuleResultV1, HookModuleState,
    HookPermissionDecision, HOOK_MODULE_DEADLINE_MS, HOOK_SCHEMA_VERSION,
};

pub type HookDispatchResultV1 = protocol::HookDispatchResultV1<EventKind>;
pub type HookSpecificOutputV1 = protocol::HookSpecificOutputV1<EventKind>;
pub type HookHostResponseV1 = protocol::HookHostResponseV1<EventKind>;

impl HookEventName for EventKind {
    fn name(&self) -> &str {
        self.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn blocked(event: EventKind) -> HookDispatchResultV1 {
        let output = HookModuleOutputV1::status(
            HookModuleState::Blocked,
            "fence_open",
            json!({"detail": "tests not run", "additionalContext": "ctx"}),
        );
        HookDispatchResultV1::new(
            event,
            vec![HookModuleResultV1::ok(
                HookModuleId::DiagnosticsFence,
                output,
            )],
        )
    }

    #[test]
    fn module_ids_use_membrane_names_in_order() {
        assert_eq!(
            serde_json::to_value(HookModuleId::MemoryRecall).unwrap(),
            json!("membrane.memory-recall")
        );
        assert_eq!(HookModuleId::ORDERED.len(), 16);
        assert_eq!(HookModuleId::ORDERED[0], HookModuleId::CortexStatus);
    }

    #[test]
    fn stop_block_projects_top_level_decision_only() {
        let response = project_hook_host_response(blocked(EventKind::Stop));
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["decision"], json!("block"));
        assert_eq!(value["reason"], json!("tests not run"));
        assert!(value.get("hookSpecificOutput").is_none());
        assert_eq!(value["membraneHook"]["event"], json!("Stop"));
    }

    #[test]
    fn pre_tool_use_block_projects_deny() {
        let response = project_hook_host_response(blocked(EventKind::PreToolUse));
        let value = serde_json::to_value(&response).unwrap();
        assert!(value.get("decision").is_none());
        assert_eq!(
            value["hookSpecificOutput"]["permissionDecision"],
            json!("deny")
        );
        assert_eq!(
            value["hookSpecificOutput"]["permissionDecisionReason"],
            json!("tests not run")
        );
        assert_eq!(
            value["hookSpecificOutput"]["additionalContext"],
            json!("ctx")
        );
    }

    #[test]
    fn unsupported_event_omits_host_projection() {
        let response = project_hook_host_response(blocked(EventKind::PreCompact));
        let value = serde_json::to_value(&response).unwrap();
        assert!(value.get("hookSpecificOutput").is_none());
        assert!(value.get("decision").is_none());
        assert_eq!(value["membraneHook"]["event"], json!("PreCompact"));
    }

    #[test]
    fn response_round_trips_and_rejects_unknown_fields() {
        let response = project_hook_host_response(blocked(EventKind::SessionStart));
        let text = serde_json::to_string(&response).unwrap();
        let back: HookHostResponseV1 = serde_json::from_str(&text).unwrap();
        assert_eq!(back.membrane_hook, response.membrane_hook);
        let extra = text.replacen('{', "{\"unexpected\":1,", 1);
        assert!(serde_json::from_str::<HookHostResponseV1>(&extra).is_err());
    }

    #[test]
    fn response_round_trips_for_every_event_kind() {
        let kinds = [
            EventKind::SessionStart,
            EventKind::UserPromptSubmit,
            EventKind::PreToolUse,
            EventKind::PostToolUse,
            EventKind::PostToolUseFailure,
            EventKind::Stop,
            EventKind::SubagentStart,
            EventKind::SubagentStop,
            EventKind::PreCompact,
            EventKind::PostCompact,
            EventKind::SessionEnd,
            EventKind::Notification,
            EventKind::Other("CustomEvent".to_owned()),
        ];
        for kind in kinds {
            let response = project_hook_host_response(blocked(kind.clone()));
            let wire = serde_json::to_string(&response).unwrap();
            let back: HookHostResponseV1 = serde_json::from_str(&wire)
                .unwrap_or_else(|error| panic!("{kind:?} failed to read: {error}"));
            assert_eq!(back.membrane_hook, response.membrane_hook, "{kind:?}");
            assert_eq!(back.decision, response.decision, "{kind:?}");
            assert_eq!(back.reason, response.reason, "{kind:?}");
            assert_eq!(back.hook_specific_output.hook_event_name, kind);
            // The wire is the contract: re-serializing the parsed value must reproduce it exactly.
            assert_eq!(serde_json::to_string(&back).unwrap(), wire, "{kind:?}");
            if kind.takes_host_projection() {
                assert_eq!(back, response, "{kind:?}");
            } else {
                let value = serde_json::to_value(&back).unwrap();
                assert!(value.get("hookSpecificOutput").is_none(), "{kind:?}");
            }
        }
    }

    #[test]
    fn projection_events_require_hook_specific_output_on_read() {
        let response = project_hook_host_response(blocked(EventKind::PreToolUse));
        let mut value = serde_json::to_value(&response).unwrap();
        value.as_object_mut().unwrap().remove("hookSpecificOutput");
        let text = value.to_string();
        assert!(serde_json::from_str::<HookHostResponseV1>(&text).is_err());
    }

    #[test]
    fn aggregate_status_reports_any_error() {
        let ok = HookModuleResultV1::skipped(HookModuleId::MemoryBump);
        let err = HookModuleResultV1::error(HookModuleId::MemoryNag, "boom");
        assert_eq!(
            aggregate_hook_status(std::slice::from_ref(&ok)),
            HookInvocationStatus::Ok
        );
        assert_eq!(
            aggregate_hook_status(&[ok, err]),
            HookInvocationStatus::Error
        );
    }
}
