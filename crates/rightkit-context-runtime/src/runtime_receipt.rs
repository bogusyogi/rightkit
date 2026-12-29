use crate::installation_identity::{InstallationIdentity, StartupClaim};
pub use rightkit_context_pipeline::runtime_receipt::*;
use rightkit_fs::{atomic_write_with_options, AtomicWriteOptions, FsError, ReplaceMode};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub fn resolve_workspace_root(
    configured: Option<std::ffi::OsString>,
    cortex_db: &Path,
) -> Result<PathBuf, RuntimeReceiptError> {
    if let Some(configured) = configured.filter(|value| !value.is_empty()) {
        return require_absolute("workspace root", PathBuf::from(configured));
    }
    let cortex_db = require_absolute("cortex database", cortex_db)?;
    let memory = cortex_db.parent();
    let cache = memory.and_then(Path::parent);
    let tools = cache.and_then(Path::parent);
    if memory
        .and_then(Path::file_name)
        .is_some_and(|name| name == "memory")
        && cache
            .and_then(Path::file_name)
            .is_some_and(|name| name == ".cache")
        && tools
            .and_then(Path::file_name)
            .is_some_and(|name| name == "tools")
    {
        return tools
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .ok_or(RuntimeReceiptError::WorkspaceUnbound(cortex_db));
    }
    Err(RuntimeReceiptError::WorkspaceUnbound(cortex_db))
}

pub fn validate_telemetry_event_binding(
    configured: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>, RuntimeReceiptError> {
    configured
        .filter(|value| !value.is_empty())
        .map(|value| require_absolute("telemetry event database", PathBuf::from(value)))
        .transpose()
}

pub fn publish_current(receipt: RuntimeReceiptV2) {
    *CURRENT_RECEIPT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(receipt);
}
