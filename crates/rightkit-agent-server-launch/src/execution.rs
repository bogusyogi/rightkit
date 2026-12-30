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
