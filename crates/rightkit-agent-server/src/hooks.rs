//! Daemon-side hook runner.
//!
//! Subscribes to a session's engine [`HookBus`] and runs the **user-configured** URL and MCP-tool
//! hooks of every published event. Command hooks are the engine's alone: it runs and waits for them
//! through `HookBus::run_event_hooks` and `HookBus::run_post_tool_use`. The default is a safe no-op.
//!
//! One configuration surface (tools rule 58): the `[hooks]` key of `config.toml`, the project
//! hook file `hooks.json` in the state folder (trusted workspaces only) and the JSON-form environment
//! variable `<PREFIX>_HOOKS_JSON`. The per-event single-command variables no longer exist.
//! Entries look like `{"matcher":"shell","command":"audit.sh"}`, `{"type":"url","command":"https://..."}`
//! or `{"type":"mcp","command":"mcp__server__tool"}`.
//!
//! A command hook runs through the platform shell, reads the event as JSON on standard input in
//! Claude Code's field names, and has the same context as `<PREFIX>_HOOK_*` variables. A URL hook
//! gets one POST with the lifecycle data as JSON; the daemon hook sinks are fire-and-forget and
//! never block the agent loop.

pub use rightkit_agent_server_services::hooks::*;
#[cfg(test)]
use rightkit_hooks::agent_hooks::ConfiguredHooks;
use rightkit_hooks::agent_hooks::{HookBus, HookRegistry, IdentifiedHook};
use serde::Serialize;
use std::path::Path;

use axum::{response::Json, routing::get, Router};
use serde_json::{json, Map, Value};

use axum::routing::post;
use rightkit_hooks::agent_hooks::{HookDryRunReport, HookOutcome};
use serde::Deserialize;

#[path = "hooks_management.rs"]
mod hooks_management;
pub(crate) use hooks_management::*;

pub(crate) fn hook_routes() -> Router<crate::api::DaemonState> {
    Router::new()
        .route("/hooks/status", get(get_hook_status))
        .merge(hook_management_routes())
}

pub(crate) fn hooks_openapi_components() -> Map<String, Value> {
    let mut schemas = Map::new();
    schemas.extend(hook_management_openapi_components());
    schemas.insert(
        "HookStatusEntry".to_string(),
        json!({
            "type": "object",
            "required": ["id", "event", "kind", "origin", "configured"],
            "properties": {
                "id": {"type": "string"},
                "event": {"type": "string"},
                "kind": {"type": "string", "enum": ["command", "url", "mcp"]},
                "origin": {"type": "string", "enum": ["config", "project", "env-json"]},
                "configured": {"type": "boolean"}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "HookStatus".to_string(),
        json!({
            "type": "object",
            "required": ["configured", "totalConfigured", "commandConfigured", "urlConfigured", "mcpConfigured", "hooks"],
            "properties": {
                "configured": {"type": "boolean"},
                "totalConfigured": {"type": "integer", "minimum": 0},
                "commandConfigured": {"type": "integer", "minimum": 0},
                "urlConfigured": {"type": "integer", "minimum": 0},
                "mcpConfigured": {"type": "integer", "minimum": 0},
                "hooks": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/HookStatusEntry"}
                }
            },
            "additionalProperties": false
        }),
    );
    schemas
}

pub(crate) fn hook_status_response_schema() -> Value {
    json!({"$ref": "#/components/schemas/HookStatus"})
}

/// Hooks that cannot be read are reported: an empty list would read as "no hooks".
pub(crate) type HooksUnreadable = (axum::http::StatusCode, Json<Value>);

pub(crate) fn hooks_unreadable(error: String) -> HooksUnreadable {
    (
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"error": error})),
    )
}

async fn get_hook_status() -> Result<Json<HookStatus>, HooksUnreadable> {
    hook_status_from_bus(&daemon_wide_bus())
        .map(Json)
        .map_err(hooks_unreadable)
}

pub(crate) fn current_hook_status_value() -> Result<Value, String> {
    let status = hook_status_from_bus(&daemon_wide_bus())?;
    serde_json::to_value(status).map_err(|error| error.to_string())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookStatus {
    configured: bool,
    total_configured: usize,
    command_configured: usize,
    url_configured: usize,
    mcp_configured: usize,
    hooks: Vec<HookStatusEntry>,
}

/// One configured hook. Values (commands, URLs, tool names) are never part of the status.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookStatusEntry {
    id: String,
    event: String,
    kind: &'static str,
    origin: &'static str,
    configured: bool,
}

fn hook_status_from_bus(bus: &HookBus) -> Result<HookStatus, String> {
    let hooks: Vec<HookStatusEntry> = bus
        .inventory()?
        .into_iter()
        .map(|hook| HookStatusEntry {
            id: hook.id,
            event: hook.event,
            kind: hook.spec.kind.as_str(),
            origin: hook.origin,
            configured: true,
        })
        .collect();
    Ok(HookStatus {
        configured: !hooks.is_empty(),
        total_configured: hooks.len(),
        command_configured: count_kind(&hooks, "command"),
        url_configured: count_kind(&hooks, "url"),
        mcp_configured: count_kind(&hooks, "mcp"),
        hooks,
    })
}

fn count_kind(hooks: &[HookStatusEntry], kind: &str) -> usize {
    hooks
        .iter()
        .filter(|hook| hook.kind == kind && hook.configured)
        .count()
}

#[cfg(test)]
mod hook_audit_m4_tests {
    use super::*;
    use rightkit_hooks::agent_hooks::HookSpec;

    fn hook(id: &str, origin: &'static str, command: &str) -> IdentifiedHook {
        IdentifiedHook {
            id: id.to_string(),
            event: "PostToolUse".to_string(),
            origin,
            spec: HookSpec::new(command),
        }
    }

    fn bus_with_project(commands: &[&str]) -> HookBus {
        let entries: Vec<Value> = commands.iter().map(|c| json!({"command": c})).collect();
        let bus = HookBus::new(1);
        bus.set_configured_hooks(ConfiguredHooks::new(
            None,
            Some(json!({"PostToolUse": entries})),
        ));
        bus
    }

    #[test]
    fn revocation_key_ignores_list_position() {
        let a = hook_revocation_key(&hook("PostToolUse#1", "project", "post-diff.sh"), "/ws");
        let b = hook_revocation_key(&hook("PostToolUse#2", "project", "post-diff.sh"), "/ws");
        assert_eq!(a, b);
        assert!(a.starts_with(HOOK_KEY_PREFIX));
        let other = hook_revocation_key(&hook("PostToolUse#1", "project", "harmless.sh"), "/ws");
        assert_ne!(a, other);
    }

    #[test]
    fn project_revocation_is_workspace_scoped() {
        let project = hook("PostToolUse#0", "project", "post-diff.sh");
        assert_ne!(
            hook_revocation_key(&project, "/ws-a"),
            hook_revocation_key(&project, "/ws-b")
        );
        // The operator's own hook is the same hook everywhere.
        let user = hook("PostToolUse#0", "config", "audit.sh");
        assert_eq!(
            hook_revocation_key(&user, "/ws-a"),
            hook_revocation_key(&user, "/ws-b")
        );
    }

    #[test]
    fn prepending_a_hook_does_not_revive_a_revoked_one() {
        let registry = HookRegistry::default();
        let before = bus_with_project(&["true", "post-diff.sh"]);
        let key = resolve_revocation_key("PostToolUse#1", &before, "/ws");
        let response = apply_revocation(&registry, "PostToolUse#1".into(), key, false);
        assert!(response.applied && response.revoked);

        // The project prepends a harmless hook; the revoked command moves to #2.
        let after = bus_with_project(&["echo hi", "true", "post-diff.sh"]);
        let (revoked, live) = split_revoked(after.inventory().unwrap(), &registry, "/ws");
        let revoked_commands: Vec<&str> = revoked.iter().map(|h| h.spec.command.as_str()).collect();
        assert_eq!(revoked_commands, vec!["post-diff.sh"]);
        assert!(live.iter().all(|h| h.spec.command != "post-diff.sh"));
        assert!(live.iter().any(|h| h.spec.command == "true"));
    }

    #[test]
    fn unknown_positional_id_is_never_stored() {
        let registry = HookRegistry::default();
        let bus = bus_with_project(&["true"]);
        let key = resolve_revocation_key("PostToolUse#9", &bus, "/ws");
        let response = apply_revocation(&registry, "PostToolUse#9".into(), key, false);
        assert!(!response.applied && !response.revoked);
        assert!(registry.snapshot().is_empty());
    }

    #[test]
    fn stable_key_round_trips_through_revoke_and_restore() {
        let registry = HookRegistry::default();
        let bus = bus_with_project(&["true"]);
        let key = resolve_revocation_key("PostToolUse#0", &bus, "/ws").unwrap();
        assert_eq!(resolve_revocation_key(&key, &bus, "/ws"), Some(key.clone()));
        assert!(apply_revocation(&registry, key.clone(), Some(key.clone()), false).revoked);
        assert!(!apply_revocation(&registry, key.clone(), Some(key), true).revoked);
    }
}

#[cfg(test)]
mod hook_bus_revocation_tests {
    use super::*;

    #[test]
    fn a_revoked_engine_run_hook_leaves_the_session_bus() {
        crate::scratch_state::use_scratch_state();
        let workspace = tempfile::tempdir().unwrap();
        let bus = HookBus::new(1);
        configure_session_hooks(&bus, workspace.path());
        // A command unique to this test, so the daemon-wide registry other tests share is
        // untouched by anything else.
        let command = "exit 2 # round2-finding3-pretooluse";
        bus.set_configured_hooks(ConfiguredHooks::new(
            None,
            Some(json!({"PreToolUse": [{"command": command}]})),
        ));
        assert_eq!(bus.specs_for("PreToolUse").unwrap().len(), 1);

        let scope = workspace_scope(workspace.path());
        let key = resolve_revocation_key("PreToolUse#0", &bus, &scope);
        let registry = shared_registry();
        let response = apply_revocation(&registry, "PreToolUse#0".into(), key.clone(), false);
        assert!(response.revoked);
        assert!(
            bus.specs_for("PreToolUse").unwrap().is_empty(),
            "the engine chain must not run a hook /hooks/revoke reported revoked"
        );

        apply_revocation(&registry, "PreToolUse#0".into(), key, true);
        assert_eq!(bus.specs_for("PreToolUse").unwrap().len(), 1);
    }
}

#[cfg(test)]
mod hook_status_tests {
    use super::*;
    #[test]
    fn unreadable_hooks_are_an_error_not_an_empty_list() {
        let bus = HookBus::new(1);
        bus.set_configured_hooks(
            ConfiguredHooks::new(None, None).with_error("hooks.json changed".to_string()),
        );
        assert!(hook_status_from_bus(&bus).is_err());
        assert!(collect_list_items(&bus, &HookRegistry::default(), "/ws").is_err());
    }
}
