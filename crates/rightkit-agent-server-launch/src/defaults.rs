//! Resolve user and workspace defaults at session admission.
use axum::http::StatusCode;
use rightkit_agent_config::HostConfig;
use rightkit_agent_recipes::{RecipeStore, RecipeStoreSnapshot};
use rightkit_agent_server_tools::profiles::*;
use std::path::{Path as FsPath, PathBuf};

pub fn default_mcp_user_config_path() -> PathBuf {
    std::env::var_os(rightkit_agent_config::env_name("MCP_CONFIG"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            rightkit_agent_config::os_home_dir_required()
                .join(".config")
                .join(crate::host_identity::config_dir())
                .join("mcp.json")
        })
}

pub fn parse_permission_decision(s: &str) -> Option<rightkit_agent_policy::PermissionDecision> {
    match s.trim().to_lowercase().as_str() {
        "allow" => Some(rightkit_agent_policy::PermissionDecision::Allow),
        "ask" => Some(rightkit_agent_policy::PermissionDecision::Ask),
        "deny" => Some(rightkit_agent_policy::PermissionDecision::Deny),
        _ => None,
    }
}

/// A missing file is an empty store. A file that exists but does not parse (partial or empty after an interrupted
/// write) is set aside as `<name>.damaged-<time>` first, so the empty store the caller starts with is never saved over
/// the only copy of the recipes.
pub fn load_recipe_store(path: &FsPath) -> RecipeStore {
    crate::store_write::load_shared_store::<RecipeStoreSnapshot>(path)
        .map(RecipeStore::from_snapshot)
        .unwrap_or_default()
}

pub fn resolve_toolset_profile(id: &str) -> Result<ToolsetProfile, StatusCode> {
    builtin_toolset_profile(id).ok_or(StatusCode::BAD_REQUEST)
}

pub fn resolve_toolset_profile_with_config(
    id: &str,
    config: &HostConfig,
) -> Result<ToolsetProfile, StatusCode> {
    toolset_profiles_for_config(config)
        .into_iter()
        .find(|profile| profile.id == id)
        .ok_or(StatusCode::BAD_REQUEST)
}
