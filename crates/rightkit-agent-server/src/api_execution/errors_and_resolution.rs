use super::*;

pub(super) fn enforce_execution_trusted_source_authority(
    headers: &HeaderMap,
) -> Result<(), ExecutionError> {
    enforce_trusted_source_authority(headers).map_err(|status| ExecutionError {
        status,
        message: "source is not authorized for execution control-plane mutations".to_string(),
    })
}

pub(super) fn enforce_execution_backend_license(state: &DaemonState) -> Result<(), ExecutionError> {
    require_license_feature(state, "execution_backends").map_err(|status| ExecutionError {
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

pub(super) fn execution_workspace_store_path(workspace_root: &std::path::Path) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("execution-workspaces.json")
}

pub(super) fn execution_process_store_path(workspace_root: &std::path::Path) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("execution-processes.json")
}

pub(crate) fn resolve_execution_backend_for_workspace(
    workspace_root: &std::path::Path,
    base_registry: &rightkit_sandbox::execution::ExecutionBackendRegistry,
    requested: Option<&str>,
) -> Result<Option<String>, String> {
    let mut registry = base_registry.clone();
    apply_execution_backend_default_override(workspace_root, &mut registry)
        .map_err(|err| err.message)?;
    let backend_id = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(registry.default_backend.as_str());
    if backend_id.is_empty() {
        return Ok(None);
    }
    let Some(backend) = registry.get(backend_id) else {
        return Err("execution backend not found".to_string());
    };
    if !backend.enabled {
        return Err("execution backend is disabled".to_string());
    }
    Ok(Some(backend_id.to_string()))
}

pub(crate) fn resolve_execution_workspace_id_for_session(
    workspace_root: &std::path::Path,
    requested: Option<&str>,
    execution_backend: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(raw_workspace_id) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let workspace_id = clean_workspace_id(Some(raw_workspace_id)).map_err(|err| err.message)?;
    let records = load_execution_workspaces(workspace_root).map_err(|err| err.message)?;
    let Some(record) = records.iter().find(|record| record.id == workspace_id) else {
        return Err("execution workspace not found".to_string());
    };
    if let Some(backend_id) = execution_backend
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if record.backend_id != backend_id {
            return Err("execution workspace belongs to a different backend".to_string());
        }
    }
    Ok(Some(workspace_id))
}

pub(crate) fn resolve_execution_workspace_path_for_session(
    workspace_root: &std::path::Path,
    requested: Option<&str>,
    execution_backend: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let Some(raw_workspace_id) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let workspace_id = clean_workspace_id(Some(raw_workspace_id)).map_err(|err| err.message)?;
    let records = load_execution_workspaces(workspace_root).map_err(|err| err.message)?;
    let Some(record) = records.iter().find(|record| record.id == workspace_id) else {
        return Err("execution workspace not found".to_string());
    };
    if let Some(backend_id) = execution_backend
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if record.backend_id != backend_id {
            return Err("execution workspace belongs to a different backend".to_string());
        }
    }
    execution_workspace_record_path(workspace_root, record).map(Some)
}
