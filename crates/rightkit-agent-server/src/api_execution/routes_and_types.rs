use super::*;

pub(crate) fn execution_routes() -> Router<DaemonState> {
    Router::new()
        .route("/execution/backends", get(list_execution_backends))
        .route(
            "/execution/backends/default",
            patch(set_execution_backend_default),
        )
        .route("/execution/backends/{id}", patch(update_execution_backend))
        .route(
            "/execution/network-profiles/{id}",
            put(save_execution_network_profile).delete(delete_execution_network_profile),
        )
        .route(
            "/execution/workspaces",
            get(list_execution_workspaces).post(create_execution_workspace),
        )
        .route(
            "/execution/processes",
            get(list_execution_processes).post(create_execution_process),
        )
        .route("/execution/processes/{id}", get(get_execution_process))
        .route(
            "/execution/processes/{id}/logs",
            get(get_execution_process_logs),
        )
        .route(
            "/execution/processes/{id}/stdin",
            post(write_execution_process_stdin),
        )
        .route(
            "/execution/processes/{id}/resize",
            post(resize_execution_process),
        )
        .route(
            "/execution/processes/{id}/kill",
            post(kill_execution_process),
        )
        .route(
            "/execution/processes/{id}/attach",
            post(attach_execution_process),
        )
        .route(
            "/execution/processes/{id}/detach",
            post(detach_execution_process),
        )
        .route("/execution/processes/{id}/ack", post(ack_execution_process))
        .route(
            "/execution/backends/{id}/doctor",
            post(doctor_execution_backend),
        )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackendDoctorQuery {
    pub(super) workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackendRegistryQuery {
    pub(super) workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionWorkspaceQuery {
    pub(super) workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionProcessQuery {
    pub(super) workspace_root: Option<String>,
    /// Only this session's processes (and its sub-agents' with `includeChildren`).
    #[serde(default, alias = "session_id")]
    pub(super) session_id: Option<String>,
    #[serde(default, alias = "include_children")]
    pub(super) include_children: Option<bool>,
    #[serde(default, alias = "running_only")]
    pub(super) running_only: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionProcessLogsQuery {
    pub(super) workspace_root: Option<String>,
    pub(super) tail_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateExecutionWorkspaceRequest {
    pub(super) backend_id: String,
    pub(super) workspace_id: Option<String>,
    pub(super) name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateExecutionProcessRequest {
    pub(super) session_id: String,
    /// Optional caller restriction; never replaces the host-owned governor.
    #[serde(default)]
    pub(super) resource_profile: Option<String>,
    #[serde(default)]
    pub(super) execution_channel: Option<String>,
    #[serde(default)]
    pub(super) pty_size: Option<rightkit_sandbox::execution::PtySize>,
    #[serde(default)]
    pub(super) persistence: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SetExecutionBackendDefaultRequest {
    pub(super) backend_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UpdateExecutionBackendRequest {
    pub(super) enabled: Option<bool>,
    pub(super) resource_limits: Option<rightkit_sandbox::execution::ResourceLimits>,
    pub(super) network_profile: Option<Option<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveExecutionNetworkProfileRequest {
    pub(super) name: Option<String>,
    pub(super) default: Option<rightkit_sandbox::execution::NetworkDefault>,
    pub(super) allow_hosts: Option<Vec<String>>,
    pub(super) allow_private_networks: Option<bool>,
    pub(super) deny_private_networks: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WriteExecutionProcessStdinRequest {
    #[serde(default)]
    pub(super) input: Option<String>,
    #[serde(default)]
    pub(super) eof: bool,
    pub(super) append_newline: Option<bool>,
    #[serde(default)]
    pub(super) input_base64: Option<String>,
    #[serde(default)]
    pub(super) lease_epoch: Option<u64>,
    #[serde(default)]
    pub(super) input_sequence: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AcknowledgeExecutionProcessRequest {
    pub(super) lease_epoch: u64,
    pub(super) sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionWorkspacePaths {
    pub(super) root: String,
    pub(super) uploads: String,
    pub(super) workspace: String,
    pub(super) outputs: String,
    pub(super) logs: String,
    pub(super) skills: String,
    pub(super) metadata: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionWorkspaceRecord {
    pub(super) id: String,
    pub(super) backend_id: String,
    pub(super) name: String,
    pub(super) status: String,
    pub(super) paths: ExecutionWorkspacePaths,
    pub(super) created_at: String,
    pub(super) updated_at: String,
}

/// The session that started a background process (the one that owns it).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionProcessStartedBy {
    pub(super) session_id: String,
    pub(super) role: Option<String>,
    pub(super) parent_session_id: Option<String>,
    /// "Main" for a chat's own session, else the sub-agent's role.
    pub(super) label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionProcessRow {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) session_id: String,
    pub(super) workspace_root: String,
    pub(super) backend_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) execution_workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) network_profile: Option<String>,
    pub(super) command: String,
    pub(super) execution_channel: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pty_size: Option<rightkit_sandbox::execution::PtySize>,
    pub(super) persistence: String,
    /// `null` for the instant an input flush holds the process lease (nothing was read).
    pub(super) attachment: Option<String>,
    pub(super) lease_epoch: Option<u64>,
    pub(super) next_input_sequence: Option<u64>,
    pub(super) last_acked_input_sequence: Option<u64>,
    pub(super) status: String,
    pub(super) status_label: String,
    pub(super) last_output_line: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) started_by: Option<ExecutionProcessStartedBy>,
    /// RFC 3339 start time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) started_at: Option<String>,
    /// Seconds run so far, or in total once it has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) running_seconds: Option<u64>,
    /// RFC 3339 time of the last output; null when it has printed nothing.
    pub(super) last_output_at: Option<String>,
    /// Seconds since the last output (since start when none), frozen at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) quiet_seconds: Option<u64>,
    /// Last non-empty output line, plain text, at most 200 characters.
    pub(super) last_line: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) started_at_ns: Option<u128>,
    pub(super) live: bool,
    pub(super) control_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) control_unavailable_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_seen_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionProcessRecord {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) session_id: String,
    pub(super) workspace_root: String,
    pub(super) backend_id: String,
    #[serde(default)]
    pub(super) execution_workspace_id: Option<String>,
    #[serde(default)]
    pub(super) network_profile: Option<String>,
    pub(super) command: String,
    #[serde(default = "default_pipe_channel")]
    pub(super) execution_channel: String,
    #[serde(default = "default_inline_persistence")]
    pub(super) persistence: String,
    #[serde(default = "default_attached")]
    pub(super) attachment: String,
    #[serde(default)]
    pub(super) lease_epoch: u64,
    #[serde(default)]
    pub(super) next_input_sequence: u64,
    #[serde(default)]
    pub(super) last_acked_input_sequence: u64,
    pub(super) status: String,
    pub(super) status_label: String,
    pub(super) last_seen_at: String,
}

pub(super) fn default_pipe_channel() -> String {
    "pipe".to_string()
}
pub(super) fn default_inline_persistence() -> String {
    "inline".to_string()
}
pub(super) fn default_attached() -> String {
    "attached".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionBackendDefaultsRecord {
    pub(super) default_backend: String,
    #[serde(default)]
    pub(super) backend_overrides: Vec<ExecutionBackendOverrideRecord>,
    #[serde(default)]
    pub(super) network_profile_overrides: Vec<rightkit_sandbox::execution::NetworkProfile>,
    pub(super) updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionBackendOverrideRecord {
    pub(super) id: String,
    pub(super) enabled: Option<bool>,
    pub(super) resource_limits: Option<rightkit_sandbox::execution::ResourceLimits>,
    pub(super) network_profile: Option<Option<String>>,
}
