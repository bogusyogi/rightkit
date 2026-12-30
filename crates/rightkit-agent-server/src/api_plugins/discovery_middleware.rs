// Daemon-state adapter for portable plugin discovery.

use super::*;

pub(crate) fn sync_runtime_middleware_from_plugins(state: &DaemonState) -> usize {
    let definitions = local_plugin_middleware_definitions(&state.plugin_dir);
    let count = definitions.len();
    let mut registry = state.runtime_middleware.lock().unwrap();
    // Every session creation comes here. Replacing reads, merges and rewrites the whole store file
    // (a megabyte once it is full), so it is done only when a plugin's middleware changed.
    if !same_plugin_middleware(&registry.middleware(), &definitions) {
        registry.replace_local_plugin_middleware(definitions);
    }
    count
}

/// Whether the plugin middleware among `registered` is what the installed plugins declare now.
fn same_plugin_middleware(
    registered: &[rightkit_agent_engine_runtime_middleware::MiddlewareDefinition],
    declared: &[rightkit_agent_engine_runtime_middleware::MiddlewareDefinition],
) -> bool {
    use rightkit_agent_engine_runtime_middleware::MiddlewareSource;
    let registered: std::collections::BTreeMap<&str, _> = registered
        .iter()
        .filter(|definition| definition.source == MiddlewareSource::LocalPlugin)
        .map(|definition| (definition.id.as_str(), definition.clone()))
        .collect();
    // A later definition replaces an earlier one with its id, as registering them does.
    let declared: std::collections::BTreeMap<&str, _> = declared
        .iter()
        .map(|definition| {
            let mut definition_as_registered = definition.clone();
            definition_as_registered.source = MiddlewareSource::LocalPlugin;
            (definition.id.as_str(), definition_as_registered)
        })
        .collect();
    registered == declared
}

#[cfg(test)]
mod same_plugin_middleware_tests {
    use super::same_plugin_middleware;
    use rightkit_agent_engine_runtime_middleware::MiddlewareSource::{BuiltIn, LocalPlugin};
    use rightkit_agent_engine_runtime_middleware::{MiddlewareDefinition, MiddlewareSource};

    fn definition(id: &str, source: MiddlewareSource, enabled: bool) -> MiddlewareDefinition {
        let template =
            rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry::default()
                .middleware()
                .into_iter()
                .next()
                .expect("a built-in middleware");
        MiddlewareDefinition {
            id: id.to_string(),
            source,
            enabled,
            ..template
        }
    }

    #[test]
    fn only_a_change_of_plugin_middleware_is_a_reason_to_write() {
        let builtin = definition("b", BuiltIn, true);
        let plugin = definition("p", LocalPlugin, true);
        let registered = [builtin, plugin.clone()];
        assert!(same_plugin_middleware(&registered, &[plugin]));
        assert!(!same_plugin_middleware(&registered, &[]));
        let off = definition("p", LocalPlugin, false);
        assert!(!same_plugin_middleware(&registered, &[off]));
        let other = definition("q", LocalPlugin, true);
        assert!(!same_plugin_middleware(&registered, &[other]));
    }
}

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
pub(super) fn refresh_runtime_plugins(state: &DaemonState) -> usize {
    let count = sync_runtime_middleware_from_plugins(state);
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
