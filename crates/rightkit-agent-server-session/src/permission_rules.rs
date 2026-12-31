//! Stored permission rules: how one is checked, shown and added to the rule file.
use std::path::Path;
use std::sync::Mutex;

use crate::defaults::parse_permission_decision;
use http::StatusCode;
use rightkit_agent_server_contract::api_stores::{
    update_permission_rule_store, PermissionRuleUpdateError, PersistentPermissionRule,
    PersistentPermissionRuleStore,
};
use serde::Deserialize;

use rightkit_agent_server_contract::project::{project_rule_key, project_rule_slots};

/// The body of a request to add one stored rule.
#[derive(Deserialize)]
pub struct AddPersistentPermissionRule {
    pub scope: String,
    pub pattern: String,
    pub effect: String,
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: Option<String>,
}

pub fn permission_decision_label(
    decision: rightkit_agent_policy::PermissionDecision,
) -> &'static str {
    match decision {
        rightkit_agent_policy::PermissionDecision::Allow => "allow",
        rightkit_agent_policy::PermissionDecision::Ask => "ask",
        rightkit_agent_policy::PermissionDecision::Deny => "deny",
    }
}

pub fn persistent_permission_rule_row(
    index: usize,
    rule: &PersistentPermissionRule,
    scope: &str,
    workspace_root: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "pattern": &rule.pattern,
        "effect": &rule.effect,
        "scope": scope,
        "workspaceRoot": workspace_root,
    })
}

pub fn validate_persistent_permission_rule(rule: &PersistentPermissionRule) -> Result<(), String> {
    if rule.pattern.trim().is_empty() {
        return Err("empty permission rule pattern".to_string());
    }
    let effect = parse_permission_decision(&rule.effect)
        .ok_or_else(|| "invalid permission rule effect".to_string())?;
    rightkit_agent_policy::Rule::new(
        rule.pattern.clone(),
        effect,
        rightkit_agent_policy::RuleSource::User,
    )
    .validate()
    .map_err(|e| e.to_string())
}

/// The HTTP status of a refused or failed rule update: the handler's own refusal as it is, a
/// storage failure (file locked too long, unreadable, unwritable) as 500 with the reason logged.
pub fn permission_rule_update_status(error: PermissionRuleUpdateError<StatusCode>) -> StatusCode {
    match error {
        PermissionRuleUpdateError::Rejected(status) => status,
        PermissionRuleUpdateError::Storage(error) => {
            tracing::error!(%error, "permission rule update refused");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

/// Add one rule to the rule file at `path` and to the store this process holds. The caller has
/// already checked that the request may change policy.
pub fn add_persistent_permission_rule(
    path: &Path,
    held: &Mutex<PersistentPermissionRuleStore>,
    body: AddPersistentPermissionRule,
) -> Result<serde_json::Value, StatusCode> {
    let pattern = body.pattern.trim();
    if pattern.is_empty() || parse_permission_decision(&body.effect).is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let rule = PersistentPermissionRule {
        pattern: pattern.to_string(),
        effect: permission_decision_label(
            parse_permission_decision(&body.effect).ok_or(StatusCode::BAD_REQUEST)?,
        )
        .to_string(),
    };
    // A malformed persisted rule is a silently dropped deny: reject before
    // it reaches the store or disk.
    validate_persistent_permission_rule(&rule).map_err(|_| StatusCode::BAD_REQUEST)?;
    // Several processes share the rule file, so this one rule is added to the rules ON DISK
    // (read again under the cross-process lock), never to a copy of this process's store: a rule
    // another process added, a deny above all, is kept. The result becomes live only after the
    // disk write succeeds, so a failed write (500) leaves no rule in memory that the client was
    // told failed.
    let row = update_permission_rule_store(path, held, |next, _held| {
        let row = match body.scope.trim().to_lowercase().as_str() {
            "user" => {
                next.user.push(rule);
                let index = next.user.len().saturating_sub(1);
                persistent_permission_rule_row(index, &next.user[index], "user", None)
            }
            "project" => {
                let workspace = body
                    .workspace_root
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or(StatusCode::BAD_REQUEST)?
                    .to_string();
                // Stored under the normalised key, so every spelling of the folder finds it.
                let key = project_rule_key(&workspace);
                if key.is_empty() {
                    return Err(StatusCode::BAD_REQUEST);
                }
                let rules = next.projects.entry(key.clone()).or_default();
                rules.push(rule.clone());
                let local = rules.len().saturating_sub(1);
                let index = project_rule_slots(next, &workspace)
                    .iter()
                    .position(|(stored, at)| *stored == key && *at == local)
                    .unwrap_or(local);
                persistent_permission_rule_row(index, &rule, "project", Some(&workspace))
            }
            _ => return Err(StatusCode::BAD_REQUEST),
        };
        Ok(Some(row))
    })
    .map_err(permission_rule_update_status)?
    .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(serde_json::json!({ "rule": row }))
}
