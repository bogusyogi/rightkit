use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{delete, get, post},
    Router,
};
use rightkit_agent_skills::{CommandAction, CommandResult};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::{
    lock_recover, now_iso, parse_workspace_trust_label, workspace_trust_key, workspace_trust_label,
    DaemonState, LiveSession,
};
use crate::api_stores::{
    update_permission_rule_store, upsert_workspace_trust_record, write_permission_rule_store,
    PersistentPermissionRule, PersistentPermissionRuleStore, WorkspaceTrustRecord,
};

pub fn permission_routes() -> Router<DaemonState> {
    Router::new()
        .route(
            "/sessions/{id}/permission-mode",
            post(set_permission_mode_handler),
        )
        .route(
            "/sessions/{id}/permission-rules",
            get(list_permission_rules_handler).post(add_permission_rule_handler),
        )
        .route(
            "/sessions/{id}/permission-rules/{index}",
            delete(delete_permission_rule_handler),
        )
        .route(
            "/permission-rules",
            get(list_persistent_permission_rules_handler)
                .post(add_persistent_permission_rule_handler),
        )
        .route(
            "/permission-rules/export",
            get(export_permission_rules_handler),
        )
        .route(
            "/permission-rules/import",
            post(import_permission_rules_handler),
        )
        .route(
            "/workspace/trust",
            get(get_workspace_trust_handler).patch(set_workspace_trust_handler),
        )
        .route(
            "/permission-rules/{index}",
            delete(delete_persistent_permission_rule_handler),
        )
        .route("/permission-denials", get(list_permission_denials_handler))
}

#[derive(Deserialize)]
pub struct SetPermissionMode {
    pub mode: String,
    /// The caller names the trust with the mode, as `--yolo` does: the session goes on in the
    /// folder it works in, trusted or not.
    #[serde(default, rename = "trustWorkspace")]
    pub trust_workspace: bool,
}

#[derive(Deserialize)]
pub struct AddPermissionRule {
    pub pattern: String,
    pub effect: String,
}

#[derive(Deserialize, Default)]
pub struct PersistentPermissionRuleQuery {
    pub scope: Option<String>,
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: Option<String>,
    /// Delete only: the pattern the client listed at this index. When given (with or without
    /// `effect`), a rule at the index that no longer matches is refused with 409 instead of
    /// deleting whatever moved into that position.
    pub pattern: Option<String>,
    /// Delete only: the effect the client listed at this index (see `pattern`).
    pub effect: Option<String>,
}

#[derive(Deserialize)]
pub struct PermissionDenialQuery {
    #[serde(rename = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct WorkspaceTrustQuery {
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: String,
}

#[derive(Deserialize)]
pub struct AddPersistentPermissionRule {
    pub scope: String,
    pub pattern: String,
    pub effect: String,
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetWorkspaceTrust {
    pub workspace_root: String,
    pub trust: String,
    pub approved_by: Option<String>,
}

#[path = "api_permissions/openapi.rs"]
mod openapi;
pub(crate) use openapi::*;

// `enforce_trusted_source_authority` / `lower_source_trust` moved to the
// binary-independent published `rightkit-agent-daemon` crate (`src/authority.rs`;
// the header name is set in `host_init.rs`) so extracted domain crates (e.g. the attention crate)
// can call the gate without depending on this binary crate. Re-exported here
// so this module's ~58 existing `crate::api_permissions::...` call sites are
// unaffected.
pub(crate) use rightkit_agent_daemon::{enforce_trusted_source_authority, lower_source_trust};

pub(crate) fn enforce_policy_mutation_authority(headers: &HeaderMap) -> Result<(), StatusCode> {
    enforce_trusted_source_authority(headers)
}

#[path = "api_permissions/handlers.rs"]
mod handlers;
pub(crate) use handlers::*;

/// In-process entry for the interactive host's mode switch (`/yolo`,
/// Shift+Tab): the same live-session change and descendant tightening the
/// `permission-mode` route performs, without an HTTP round trip.
///
/// Tools rule 62: `Bypass` in an untrusted workspace is refused with a message naming the trust
/// state; the live mode is left unchanged. `granted`: the caller named the trust too (`--yolo`).
pub(crate) fn apply_live_permission_mode(
    state: &DaemonState,
    live: &std::sync::Arc<LiveSession>,
    mode: rightkit_agent_policy::PermissionMode,
    granted: bool,
) -> Result<(), String> {
    if let Some(message) = permission_mode_refusal(state, live, mode, granted) {
        return Err(message);
    }
    set_permission_mode_and_tighten_descendants(state, live, mode);
    Ok(())
}

#[path = "api_permissions/serialization.rs"]
mod serialization;
pub(crate) use serialization::*;

#[path = "api_permissions/command_renderer.rs"]
mod command_renderer;
pub use command_renderer::*;

#[cfg(test)]
mod workspace_trust_answer_tests {
    use super::*;

    #[test]
    fn the_answer_follows_the_trust_file() {
        let scratch = tempfile::tempdir().expect("scratch");
        let root = scratch.path().canonicalize().expect("canonical");
        let root = root.to_str().expect("utf-8 path");
        let mut state = crate::scratch_state::scratch_daemon();
        state.workspace_trust_store_path = scratch.path().join("workspace-trust.json");
        upsert_workspace_trust_record(
            &state.workspace_trust_store_path,
            workspace_trust_key(root),
            WorkspaceTrustRecord {
                trust: "trusted".to_string(),
                approved_by: Some("user".to_string()),
                updated_at: String::new(),
            },
        )
        .expect("write store");
        let trusted = || workspace_trust_json(&state, root).expect("answer").0["trusted"] == true;
        assert!(trusted());
        std::fs::remove_file(&state.workspace_trust_store_path).expect("remove");
        assert!(!trusted());
    }
}

#[cfg(test)]
mod session_row_permission_mode_tests {
    use super::*;
    use rightkit_agent_policy::PermissionMode;

    #[tokio::test]
    async fn a_session_row_carries_the_live_mode_in_the_spelling_the_route_accepts() {
        let _ = rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            rightkit_agent_coding_tools::process_resource_authority::ResourceProfile::Expanded,
        );
        let state = crate::scratch_state::scratch_daemon();
        let workspace = std::env::temp_dir().to_string_lossy().to_string();
        let live = state.create_session("row-permission-mode", None, &workspace, "mode", None);
        let tx = live
            .permission_mode_tx
            .as_ref()
            .expect("a live session has a mode channel");
        for mode in [
            PermissionMode::Plan,
            PermissionMode::Ask,
            PermissionMode::AcceptEdits,
            PermissionMode::AutoSafe,
            PermissionMode::Bypass,
        ] {
            tx.send_replace(mode);
            let row = crate::api::session_row(&live);
            let wire = row["permissionMode"]
                .as_str()
                .expect("the session row carries permissionMode");
            assert_eq!(wire, mode.wire_name());
            assert_eq!(
                rightkit_agent_policy::parse_permission_mode_strict(wire),
                Some(mode)
            );
            assert_eq!(parse_requested_permission_mode(wire), Some(mode));
        }
    }

    #[test]
    fn the_session_row_contract_lists_the_permission_mode() {
        let schemas = crate::api::session_openapi_components();
        let property = &schemas["SessionRow"]["properties"]["permissionMode"];
        let spellings: Vec<&str> = property["enum"]
            .as_array()
            .expect("permissionMode lists its spellings")
            .iter()
            .filter_map(|value| value.as_str())
            .collect();
        for mode in [
            PermissionMode::Plan,
            PermissionMode::Ask,
            PermissionMode::AcceptEdits,
            PermissionMode::AutoSafe,
            PermissionMode::Bypass,
        ] {
            assert!(spellings.contains(&mode.wire_name()), "{mode:?}");
        }
    }
}
