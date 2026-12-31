//! Workspace execution defaults and effective backend settings.
use axum::{
    http::StatusCode,
    response::{IntoResponse, Json},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug)]
pub struct ExecutionError {
    pub status: StatusCode,
    pub message: String,
}

impl ExecutionError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for ExecutionError {
    fn into_response(self) -> axum::response::Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

pub fn execution_backend_default_store_path(workspace_root: &std::path::Path) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("execution-backends.json")
}

pub fn apply_execution_backend_default_override(
    workspace_root: &std::path::Path,
    registry: &mut rightkit_sandbox::execution::ExecutionBackendRegistry,
) -> Result<(), ExecutionError> {
    let Some(record) = load_execution_backend_settings(workspace_root)? else {
        return Ok(());
    };
    if registry.get(&record.default_backend).is_some() {
        registry.default_backend = record.default_backend;
    }
    for profile in record.network_profile_overrides {
        if let Some(existing) = registry
            .network_profiles
            .iter_mut()
            .find(|existing| existing.id == profile.id)
        {
            *existing = profile;
        } else {
            registry.network_profiles.push(profile);
        }
    }
    registry
        .network_profiles
        .sort_by(|left, right| left.id.cmp(&right.id));
    for override_record in record.backend_overrides {
        if let Some(backend) = registry
            .backends
            .iter_mut()
            .find(|backend| backend.id == override_record.id)
        {
            if let Some(enabled) = override_record.enabled {
                backend.enabled = enabled;
            }
            if let Some(resource_limits) = override_record.resource_limits {
                backend.resource_limits = resource_limits;
            }
            if let Some(network_profile) = override_record.network_profile {
                backend.network_profile = network_profile;
            }
        }
    }
    Ok(())
}

pub fn resolve_execution_backend_network_profile(
    workspace_root: &std::path::Path,
    base_registry: &rightkit_sandbox::execution::ExecutionBackendRegistry,
    backend_id: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(backend_id) = backend_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let mut registry = base_registry.clone();
    apply_execution_backend_default_override(workspace_root, &mut registry)
        .map_err(|err| err.message)?;
    Ok(registry
        .get(backend_id)
        .and_then(|backend| normalize_network_profile(backend.network_profile.clone())))
}

pub fn resolve_execution_backend_resource_limits(
    workspace_root: &std::path::Path,
    base_registry: &rightkit_sandbox::execution::ExecutionBackendRegistry,
    backend_id: Option<&str>,
) -> Result<Option<rightkit_agent_coding_tools::ExecutionResourceLimits>, String> {
    let Some(backend_id) = backend_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let mut registry = base_registry.clone();
    apply_execution_backend_default_override(workspace_root, &mut registry)
        .map_err(|err| err.message)?;
    Ok(registry.get(backend_id).map(|backend| {
        let limits = &backend.resource_limits;
        rightkit_agent_coding_tools::ExecutionResourceLimits {
            cpu: limits.cpu,
            memory_mb: limits.memory_mb,
            disk_mb: limits.disk_mb,
        }
    }))
}

pub fn load_execution_backend_settings(
    workspace_root: &std::path::Path,
) -> Result<Option<ExecutionBackendDefaultsRecord>, ExecutionError> {
    let path = execution_backend_default_store_path(workspace_root);
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|e| ExecutionError::internal(format!("read execution backend defaults: {e}")))?;
    let record = serde_json::from_str(&content)
        .map_err(|e| ExecutionError::internal(format!("parse execution backend defaults: {e}")))?;
    Ok(Some(record))
}

pub fn normalize_network_profile(network_profile: Option<String>) -> Option<String> {
    network_profile.and_then(|value| {
        let trimmed = value.trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionBackendDefaultsRecord {
    pub default_backend: String,
    #[serde(default)]
    pub backend_overrides: Vec<ExecutionBackendOverrideRecord>,
    #[serde(default)]
    pub network_profile_overrides: Vec<rightkit_sandbox::execution::NetworkProfile>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionBackendOverrideRecord {
    pub id: String,
    pub enabled: Option<bool>,
    pub resource_limits: Option<rightkit_sandbox::execution::ResourceLimits>,
    pub network_profile: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionWorkspacePaths {
    pub root: String,
    pub uploads: String,
    pub workspace: String,
    pub outputs: String,
    pub logs: String,
    pub skills: String,
    pub metadata: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionWorkspaceRecord {
    pub id: String,
    pub backend_id: String,
    pub name: String,
    pub status: String,
    pub paths: ExecutionWorkspacePaths,
    pub created_at: String,
    pub updated_at: String,
}

pub fn execution_workspace_store_path(workspace_root: &std::path::Path) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("execution-workspaces.json")
}

pub fn load_execution_workspaces(
    workspace_root: &std::path::Path,
) -> Result<Vec<ExecutionWorkspaceRecord>, ExecutionError> {
    let path = execution_workspace_store_path(workspace_root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|e| ExecutionError::internal(format!("read execution workspaces: {e}")))?;
    serde_json::from_str(&content)
        .map_err(|e| ExecutionError::internal(format!("parse execution workspaces: {e}")))
}

pub fn clean_workspace_id(value: Option<&str>) -> Result<String, ExecutionError> {
    let id = value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("workspace-{}", current_epoch_millis()));
    if id == "." || id == ".." {
        return Err(ExecutionError::bad_request(
            "workspaceId must not be '.' or '..'",
        ));
    }
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(ExecutionError::bad_request(
            "workspaceId may contain only letters, numbers, '.', '-' and '_'",
        ));
    }
    Ok(id)
}

pub fn normalize_lexical(path: &std::path::Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

pub fn current_epoch_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

pub fn execution_workspace_record_path(
    workspace_root: &std::path::Path,
    record: &ExecutionWorkspaceRecord,
) -> Result<PathBuf, String> {
    let raw_path = PathBuf::from(&record.paths.workspace);
    let path = if raw_path.is_absolute() {
        normalize_lexical(&raw_path)
    } else {
        normalize_lexical(&workspace_root.join(raw_path))
    };
    let normalized_workspace = normalize_lexical(workspace_root);
    if !path.starts_with(&normalized_workspace) {
        return Err("execution workspace path must stay inside workspaceRoot".to_string());
    }
    std::fs::create_dir_all(&path)
        .map_err(|err| format!("create execution workspace path: {err}"))?;
    Ok(path)
}

pub fn resolve_execution_backend_for_workspace(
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

pub fn resolve_execution_workspace_id_for_session(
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

pub fn resolve_execution_workspace_path_for_session(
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
