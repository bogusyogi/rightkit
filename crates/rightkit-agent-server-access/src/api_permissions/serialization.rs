use super::*;
pub use crate::api_stores::strip_verbatim_prefix;
pub use rightkit_agent_server_services::permission_rules::{
    add_persistent_permission_rule, AddPersistentPermissionRule,
};
pub(super) use rightkit_agent_server_services::permission_rules::{
    permission_decision_label, permission_rule_update_status, persistent_permission_rule_row,
    validate_persistent_permission_rule,
};
pub use rightkit_agent_server_services::project::{
    project_rule_key, project_rule_slots, project_rules_for,
};
pub use rightkit_agent_server_session::defaults::parse_permission_decision;
pub(super) use rightkit_agent_server_session::live_session::permission_mode_label;
pub use rightkit_agent_server_session::live_session::{
    live_session_permission_mode, live_session_permission_mode_wire,
};

pub(super) fn permission_rule_source_label(
    source: rightkit_agent_policy::RuleSource,
) -> &'static str {
    match source {
        rightkit_agent_policy::RuleSource::Builtin => "builtin",
        rightkit_agent_policy::RuleSource::Project => "project",
        rightkit_agent_policy::RuleSource::User => "user",
        rightkit_agent_policy::RuleSource::Session => "session",
    }
}

pub(super) fn permission_rule_row(
    index: usize,
    rule: &rightkit_agent_policy::Rule,
) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "pattern": &rule.pattern,
        "effect": permission_decision_label(rule.effect),
        "source": permission_rule_source_label(rule.source),
    })
}

pub(super) fn persistent_permission_rules_json(
    state: &AccessCtx,
    store: &PersistentPermissionRuleStore,
    scope: &str,
    workspace_root: Option<&str>,
) -> Result<serde_json::Value, StatusCode> {
    match scope {
        "all" => Ok(serde_json::json!({
            "permissionRuleStorePath": state.permission_rule_store_path.display().to_string(),
            "user": store
                .user
                .iter()
                .enumerate()
                .map(|(index, rule)| persistent_permission_rule_row(index, rule, "user", None))
                .collect::<Vec<_>>(),
            "projects": store.projects,
        })),
        "user" => Ok(serde_json::json!({
            "permissionRuleStorePath": state.permission_rule_store_path.display().to_string(),
            "scope": "user",
            "rules": store
                .user
                .iter()
                .enumerate()
                .map(|(index, rule)| persistent_permission_rule_row(index, rule, "user", None))
                .collect::<Vec<_>>(),
        })),
        "project" => {
            let workspace = workspace_root
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(StatusCode::BAD_REQUEST)?;
            let rules = project_rules_for(store, workspace);
            Ok(serde_json::json!({
                "permissionRuleStorePath": state.permission_rule_store_path.display().to_string(),
                "scope": "project",
                "workspaceRoot": workspace,
                "rules": rules
                    .iter()
                    .enumerate()
                    .map(|(index, rule)| {
                        persistent_permission_rule_row(index, rule, "project", Some(workspace))
                    })
                    .collect::<Vec<_>>(),
            }))
        }
        _ => Err(StatusCode::BAD_REQUEST),
    }
}

pub(super) fn validate_permission_rule_store(
    store: &PersistentPermissionRuleStore,
) -> Result<(), String> {
    for rule in &store.user {
        validate_persistent_permission_rule(rule)?;
    }
    for rules in store.projects.values() {
        for rule in rules {
            validate_persistent_permission_rule(rule)?;
        }
    }
    Ok(())
}
