use crate::WorkspaceError;
use rightkit_pdf::font::{system_font_families, FontCatalog};

/// The first call walks the host font directories (`FontCatalog::shared()` loads them once per
/// process) — filesystem work that must not run on the IPC/UI thread. Later calls hit the warm
/// shared catalog but still run on the blocking pool for symmetry.
#[tauri::command]
pub async fn list_system_fonts() -> Result<Vec<String>, WorkspaceError> {
    tauri::async_runtime::spawn_blocking(|| {
        Ok(system_font_families(&FontCatalog::shared().list_entries()))
    })
    .await
    .map_err(|e| WorkspaceError::Other(e.to_string()))?
}
