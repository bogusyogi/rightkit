use super::*;

pub(super) fn enforce_execution_trusted_source_authority(
    headers: &HeaderMap,
) -> Result<(), ExecutionError> {
    enforce_trusted_source_authority(headers).map_err(|status| ExecutionError {
        status,
        message: "source is not authorized for execution control-plane mutations".to_string(),
    })
}

pub(super) fn enforce_execution_backend_license(
    state: &ExtensionsCtx,
) -> Result<(), ExecutionError> {
    state
        .license
        .require_license_feature("execution_backends")
        .map_err(|status| ExecutionError {
            status,
            message: "execution backends require a Pro license".to_string(),
        })
}

pub(super) fn allows_free_terminal_control(process: &ExecutionProcessRow) -> bool {
    process.kind == "terminalSession" && process.backend_id == "local"
}

pub(super) fn execution_workspace_root(query: &ExecutionWorkspaceQuery) -> PathBuf {
    optional_workspace_root(query.workspace_root.as_deref())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub(super) fn optional_workspace_root(value: Option<&str>) -> Option<PathBuf> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(super) fn execution_process_store_path(workspace_root: &std::path::Path) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("execution-processes.json")
}
