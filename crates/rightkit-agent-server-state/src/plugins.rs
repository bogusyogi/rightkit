//! Keep runtime middleware synchronized with the discovered plugins.

use crate::api::DaemonState;
use rightkit_agent_engine_api_integrations::discovery::local_plugin_middleware_definitions;

pub fn sync_runtime_middleware_from_plugins(state: &DaemonState) -> usize {
    sync_plugin_middleware(&state.plugin_dir, &state.runtime_middleware)
}

/// The same over a plugin folder and a middleware registry, for a caller without the daemon state.
pub fn sync_plugin_middleware(
    plugin_dir: &std::path::Path,
    registry: &std::sync::Mutex<
        rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry,
    >,
) -> usize {
    let definitions = local_plugin_middleware_definitions(plugin_dir);
    let count = definitions.len();
    let mut registry = registry.lock().unwrap();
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
