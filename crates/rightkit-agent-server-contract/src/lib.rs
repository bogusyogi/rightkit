//! Foundation types of `rightkit-agent-server`, which re-exports them. Nothing here depends on
//! the server's routes or runtime.

pub mod api_stores;
pub mod host_options;
pub mod model_policy;
pub mod notifications;
pub mod project;
pub mod project_binding;
pub mod rewind;
pub mod session_lease;
pub mod skills_ctx;
pub mod store_write;
pub mod tui_plugin_slots;
pub mod tui_status_script;

#[derive(serde::Deserialize)]
pub struct WorkspaceQuery {
    #[serde(default)]
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: String,
}

/// A message attachment on the daemon wire.
#[derive(serde::Deserialize, serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    #[serde(rename = "type")]
    pub attachment_type: String,
    pub data: String,
    pub mime_type: String,
}

#[cfg(test)]
mod tests;
