pub use rightkit_agent_server_state::plugins::sync_runtime_middleware_from_plugins;
// Daemon-state adapter for portable plugin discovery.

use super::*;

/// A plugin id is one folder name: letters, digits, `-`, `_` and inner dots, never starting with
/// a dot, so `.` and `..` cannot name a folder outside the plugin directory.
pub(super) fn validate_plugin_id(id: &str) -> bool {
    !id.trim().is_empty()
        && !id.starts_with('.')
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
}

/// Mutation routes call this after updating installed plugin state. Read-only
/// middleware inspection must not trigger catalog rebuilds or revisions.
pub(super) fn refresh_runtime_plugins(state: &ExtensionsCtx) -> usize {
    let count = rightkit_agent_server_session::plugin_middleware::sync_plugin_middleware(
        &state.plugin_dir,
        &state.runtime_middleware,
    );
    // list_sessions snapshots handles and releases the daemon-wide lock.
    for session in state.list_sessions() {
        session.tool_catalog.refresh();
    }
    count
}

pub(super) fn copy_plugin_tree(src: &FsPath, dst: &FsPath) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|error| error.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if file_type.is_dir() {
            copy_plugin_tree(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            std::fs::copy(&src_path, &dst_path).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}
