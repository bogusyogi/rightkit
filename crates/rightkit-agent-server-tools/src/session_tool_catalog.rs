use rightkit_agent_coding_tools::ToolRegistry;
use rightkit_agent_engine_core::provider_turn_boundary::{
    BoundarySendOutcome, ProviderBoundarySender, ProviderBoundaryUpdate,
};
use std::sync::{Arc, Mutex};

const TOOL_NAMES: [&str; 5] = [
    "blueprint_recall",
    "blueprint_search",
    "blueprint_expand",
    "membrane_memory_read",
    "membrane_source_read",
];

type Rebuild = Box<dyn Fn() -> ToolRegistry + Send + Sync>;

fn with_model_profile(
    registry: ToolRegistry,
    lazy_tool_loading: bool,
    model_interface: rightkit_agent_coding_tools::ModelToolInterface,
) -> ToolRegistry {
    registry
        .with_lazy_loading(lazy_tool_loading)
        .with_model_interface(model_interface)
}

pub fn model_interface_from_config(
    config: rightkit_agent_config::ModelToolInterfaceConfig,
) -> rightkit_agent_coding_tools::ModelToolInterface {
    match config {
        rightkit_agent_config::ModelToolInterfaceConfig::LegacyPromoted => {
            rightkit_agent_coding_tools::ModelToolInterface::LegacyPromoted
        }
        rightkit_agent_config::ModelToolInterfaceConfig::FixedV1 => {
            rightkit_agent_coding_tools::ModelToolInterface::FixedV1
        }
    }
}

/// Host-owned snapshot used by projection surfaces that only describe tools.
/// Answered from the static capability table — no tool handler is
/// constructed for a metadata query.
pub fn default_tool_capabilities() -> Vec<rightkit_agent_coding_tools::registry::ToolCapability> {
    rightkit_agent_coding_tools::registry::default_tool_capabilities()
}

/// Inputs for [`build_session_tool_registry_for_plugins`].
pub struct SessionToolRegistryRequest<'a> {
    pub plugin_scope: (std::path::PathBuf, &'a [String]),
    pub safe_mode: bool,
    pub role_allowed_tools: Option<&'a Vec<String>>,
    pub requested_allowed_tools: &'a [String],
    pub requested_disallowed_tools: &'a [String],
    pub lazy_tool_loading: bool,
    pub model_interface: rightkit_agent_coding_tools::ModelToolInterface,
    pub memory: Option<(
        Arc<dyn rightkit_memory_client::backend::MemoryBackend>,
        &'a str,
    )>,
}

/// Host composition owns executable session registries. API/config surfaces
/// delegate here so they cannot construct a peer registry authority.
pub fn build_session_tool_registry_for_plugins(
    request: SessionToolRegistryRequest<'_>,
) -> ToolRegistry {
    let SessionToolRegistryRequest {
        plugin_scope,
        safe_mode,
        role_allowed_tools,
        requested_allowed_tools,
        requested_disallowed_tools,
        lazy_tool_loading,
        model_interface,
        memory,
    } = request;
    let (plugin_dir, enabled_plugins) = plugin_scope;
    let filter = effective_tool_filter(
        role_allowed_tools,
        requested_allowed_tools,
        requested_disallowed_tools,
    );
    let filter = if safe_mode {
        Some(safe_mode_tool_filter(filter, requested_disallowed_tools))
    } else {
        filter
    };

    let mut registry = if let Some(selected) = &filter {
        with_model_profile(
            if safe_mode {
                ToolRegistry::build_for_allowed(selected)
            } else {
                ToolRegistry::build_with_plugins_for_session(
                    Some(selected),
                    plugin_dir,
                    enabled_plugins,
                )
            },
            lazy_tool_loading,
            model_interface,
        )
    } else if requested_disallowed_tools.is_empty() {
        with_model_profile(
            if safe_mode {
                ToolRegistry::build_default()
            } else {
                ToolRegistry::build_with_plugins_for_session(None, plugin_dir, enabled_plugins)
            },
            lazy_tool_loading,
            model_interface,
        )
    } else {
        let denied = requested_disallowed_tools
            .iter()
            .map(|tool| tool.as_str())
            .collect::<std::collections::HashSet<_>>();
        let base = if safe_mode {
            ToolRegistry::build_default()
        } else {
            ToolRegistry::build_with_plugins_for_session(None, plugin_dir.clone(), enabled_plugins)
        };
        let names = base
            .all()
            .iter()
            .map(|tool| tool.name().to_string())
            .filter(|name| !denied.contains(name.as_str()))
            .collect::<Vec<_>>();
        with_model_profile(
            if safe_mode {
                ToolRegistry::build_for_allowed(&names)
            } else {
                ToolRegistry::build_with_plugins_for_session(
                    Some(&names),
                    plugin_dir,
                    enabled_plugins,
                )
            },
            lazy_tool_loading,
            model_interface,
        )
    };

    // Canonical Membrane read aliases are always available unless explicitly
    // denied. They expose only existing read operations and remain gated by
    // the per-session attested transport and registry identity at execution.
    rightkit_memory_client::blueprint_tools::register(&mut registry, |name| {
        !requested_disallowed_tools.iter().any(|tool| tool == name)
            && (filter
                .as_ref()
                .is_none_or(|selected| selected.iter().any(|tool| tool == name))
                || TOOL_NAMES.contains(&name))
    });

    if registry.get("run_program").is_some() {
        registry.replace(Box::new(
            rightkit_agent_coding_tools::code_mode::RunProgramTool::new(&registry),
        ));
    }

    // memory_save is registered by this crate, not taken from the shared memory-client crate:
    // this crate's tool refuses every write whose origin is not the user's own session unless the
    // operator approved that exact call (`memory_write_is_authorized`), where the shared tool
    // asks only for content that came from outside (`durable_write_is_authorized`).
    if let Some((backend, workspace_root)) = memory {
        let allowed = match &filter {
            Some(selected) => selected.iter().any(|tool| tool == "memory_save"),
            None => !requested_disallowed_tools
                .iter()
                .any(|tool| tool == "memory_save"),
        };
        if allowed {
            // This host keeps no provenance table (contract rules 16 and 45).
            registry.register(Box::new(
                rightkit_memory_client::memory_save_tool::MemorySaveTool::without_provenance(
                    backend,
                    workspace_root,
                ),
            ));
        }
    }

    // A host that must control tools the shared tools crate registers (its media tools take a
    // model-chosen `binary` and `extra_args`) replaces them here, once per registry. Only tools
    // already registered are replaced, so no filter above is widened.
    crate::host_options::apply_tool_registry_controls(&mut registry);

    // Final authoritative policy, applied AFTER the builders: build_for_allowed
    // unions ALWAYS_ON tools and expands group aliases (shell -> powershell,
    // git -> git_read/...) onto the filtered selection, so a deny checked only
    // against the pre-expansion list can be reintroduced — and in safe mode the
    // union could add back tools that are not read-only (mcp_call). Denies and
    // the safe-mode read-only ceiling bind the registry that actually runs.
    apply_post_build_policy(&mut registry, safe_mode, requested_disallowed_tools);
    if let Some(selected) = &filter {
        apply_read_only_ceiling(&mut registry, selected);
    }
    registry.refresh_tool_search_catalog();
    registry
}

/// Put the tools of the session's `expose = "direct"` MCP servers into `registry` under their
/// qualified names, never withheld from the model's tool list. Safe mode registers none (it
/// strips every MCP path); a `--tools` allow-list that names `mcp__` tools admits only those, and
/// a deny removes the name, so a direct tool obeys the same filters `mcp_call` does.
pub fn register_direct_mcp_tools(
    registry: &mut ToolRegistry,
    defs: &[rightkit_mcp::agent_mcp::McpToolDef],
    safe_mode: bool,
    role_allowed_tools: Option<&Vec<String>>,
    requested_allowed_tools: &[String],
    requested_disallowed_tools: &[String],
) {
    if safe_mode || defs.is_empty() {
        return;
    }
    let allowed = effective_tool_filter(
        role_allowed_tools,
        requested_allowed_tools,
        requested_disallowed_tools,
    );
    let mut added = Vec::new();
    // An allow-list keeps MCP tools unless it names some (`mcp__...`): then only those. Names are exact or
    // globs (`mcp__*`, `mcp__server__*`), as in `--tools` and `--exclude-tools`.
    let name_filter = rightkit_mcp::agent_mcp::McpToolNameFilter {
        include: allowed
            .as_ref()
            .map(|selected| {
                selected
                    .iter()
                    .filter(|tool| tool.starts_with("mcp__"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
        exclude: requested_disallowed_tools.to_vec(),
    };
    for def in defs {
        if rightkit_agent_coding_tools::mcp_tools::mcp_definition_changed(def) {
            continue;
        }
        let name = def.name.as_str();
        let permitted = name_filter.selects(name);
        if permitted && registry.get(name).is_none() {
            registry.register(Box::new(
                rightkit_agent_coding_tools::mcp_tools::McpDirectTool::new(def),
            ));
            added.push(name.to_string());
        }
    }
    if !added.is_empty() {
        registry.add_eager_tools(added);
        registry.refresh_tool_search_catalog();
    }
}

/// Put the tools of the session's deferred MCP servers into `registry` under their qualified
/// names without making them eager: a registered non-eager tool whose `defer_schema_by_default()`
/// is true stays out of the tools block until `tool_search` scopes it. Same filters as
/// [`register_direct_mcp_tools`]; a name already registered (a `direct` tool) is never downgraded.
pub fn register_deferred_mcp_tools(
    registry: &mut ToolRegistry,
    defs: &[rightkit_mcp::agent_mcp::McpToolDef],
    safe_mode: bool,
    role_allowed_tools: Option<&Vec<String>>,
    requested_allowed_tools: &[String],
    requested_disallowed_tools: &[String],
) {
    if safe_mode || defs.is_empty() {
        return;
    }
    let allowed = effective_tool_filter(
        role_allowed_tools,
        requested_allowed_tools,
        requested_disallowed_tools,
    );
    let mut added = false;
    let name_filter = rightkit_mcp::agent_mcp::McpToolNameFilter {
        include: allowed
            .as_ref()
            .map(|selected| {
                selected
                    .iter()
                    .filter(|tool| tool.starts_with("mcp__"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
        exclude: requested_disallowed_tools.to_vec(),
    };
    for def in defs {
        if rightkit_agent_coding_tools::mcp_tools::mcp_definition_changed(def) {
            continue;
        }
        let name = def.name.as_str();
        let permitted = name_filter.selects(name);
        if permitted && registry.get(name).is_none() {
            registry.register(Box::new(
                rightkit_agent_coding_tools::mcp_tools::McpDirectTool::new_deferred(def),
            ));
            added = true;
        }
    }
    if added {
        registry.refresh_tool_search_catalog();
    }
}

/// Names approved under safe mode: every read-only builtin capability plus
/// the host-owned Blueprint read paths in [`TOOL_NAMES`], which are
/// registered by the host outside the builtin factory table. This set is the
/// single authority for both the pre-build filter and the post-build policy
/// so the two cannot drift — the regression this fixes was the post-build
/// policy rebuilding the set from `build_default()` alone and stripping the
/// host-registered Blueprint tools it had just admitted.
fn approved_read_only_tool_names() -> std::collections::HashSet<String> {
    let mut read_only: std::collections::HashSet<String> = default_tool_capabilities()
        .into_iter()
        .filter(|capability| capability.read_only)
        .map(|capability| capability.name)
        .collect();
    read_only.insert("exec".to_string());
    read_only.extend(TOOL_NAMES.iter().map(|name| (*name).to_string()));
    read_only
}

/// Remove explicitly denied names and, under safe mode, every registration
/// that is not an approved read-only tool (builtin read-only capabilities
/// plus host-owned read paths). Runs after construction so it binds the
/// post-expansion registry; `remove` keeps the tool_search catalog in sync.
/// Plugin tools are never in the approved set, so safe mode still strips
/// them; denies still bind afterward regardless of read-only status.
fn apply_post_build_policy(
    registry: &mut ToolRegistry,
    safe_mode: bool,
    requested_disallowed_tools: &[String],
) {
    if safe_mode {
        let read_only = approved_read_only_tool_names();
        let non_read_only = registry
            .all()
            .iter()
            .map(|tool| tool.name().to_string())
            .filter(|name| !read_only.contains(name))
            .collect::<Vec<_>>();
        for name in non_read_only {
            registry.remove(&name);
        }
    }
    for name in requested_disallowed_tools {
        registry.remove(name);
    }
}

/// Tools that edit the workspace. A tool list that names none of them is a read-only one.
const EDITING_TOOL_NAMES: &[&str] = &[
    "write_file",
    "edit_file",
    "multi_edit",
    "apply_patch",
    "undo_edit",
    "notebook",
    "file_service",
    "git_write",
];

/// Tools that keep the session's own notes and answers and change nothing outside it.
const SESSION_TOOL_NAMES: &[&str] = &[
    "tool_search",
    "todo_write",
    "ask_user",
    "exit_plan_mode",
    "finalize_artifact",
    "get_time",
    "sequentialthinking",
    "research_report",
];

/// A role or toolset whose tool list names no editing tool gets none by way of another name.
/// `build_for_allowed` adds tools nobody asked for (`read_file` brings `file_service`, `git`
/// brings `git_write`, every list brings `mcp_call`), and a read-only helper moved and deleted
/// files with them. Such a list gets what only reads, and what it names itself (the verifier
/// names `shell`, which the sandbox runs read-only).
fn apply_read_only_ceiling(registry: &mut ToolRegistry, selected: &[String]) {
    let named = selected
        .iter()
        .map(String::as_str)
        .collect::<std::collections::HashSet<_>>();
    if EDITING_TOOL_NAMES.iter().any(|tool| named.contains(tool)) {
        return;
    }
    let read_only = default_tool_capabilities()
        .into_iter()
        .filter(|capability| capability.read_only)
        .map(|capability| capability.name)
        .collect::<std::collections::HashSet<_>>();
    let changing = registry
        .all()
        .iter()
        .map(|tool| tool.name().to_string())
        .filter(|name| {
            let name = name.as_str();
            !(read_only.contains(name)
                || named.contains(name)
                || SESSION_TOOL_NAMES.contains(&name)
                || TOOL_NAMES.contains(&name))
        })
        .collect::<Vec<_>>();
    for name in changing {
        registry.remove(&name);
    }
}

fn safe_mode_tool_filter(
    requested_filter: Option<Vec<String>>,
    requested_disallowed_tools: &[String],
) -> Vec<String> {
    let read_only = approved_read_only_tool_names();
    let denied = requested_disallowed_tools
        .iter()
        .map(String::as_str)
        .collect::<std::collections::HashSet<_>>();
    let mut selected = requested_filter.unwrap_or_else(|| read_only.iter().cloned().collect());
    selected.retain(|tool| read_only.contains(tool) && !denied.contains(tool.as_str()));
    selected.sort();
    selected.dedup();
    selected
}

#[derive(Default)]
struct CatalogState {
    rebuild: Option<Rebuild>,
    active: Option<Arc<ToolRegistry>>,
    revision: u64,
}

/// Retains creation-time tool policy, not a second live registry. Both initial
/// construction and plugin refresh use the same builder. The engine owns the
/// active registry and adopts replacements at its existing provider boundary.
pub struct SessionToolCatalog {
    session_id: String,
    boundary: ProviderBoundarySender,
    state: Mutex<CatalogState>,
}

impl SessionToolCatalog {
    pub fn new(session_id: String, boundary: ProviderBoundarySender) -> Self {
        Self {
            session_id,
            boundary,
            state: Mutex::new(CatalogState::default()),
        }
    }

    pub fn bind(
        &self,
        rebuild: impl Fn() -> ToolRegistry + Send + Sync + 'static,
    ) -> Arc<ToolRegistry> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        assert!(state.rebuild.is_none(), "session catalog already bound");
        let tools = Arc::new(rebuild());
        state.active = Some(Arc::clone(&tools));
        state.rebuild = Some(Box::new(rebuild));
        tracing::debug!(session_id = %self.session_id, "session_tool_catalog_bound");
        tools
    }

    /// Call after releasing manifest/activation/session locks. Serializing
    /// rebuild and publication prevents a slow older refresh winning a race.
    /// Before bind, startup will read current manifests and activation state.
    pub fn refresh(&self) -> Option<BoundarySendOutcome> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let rebuild = state.rebuild.as_ref()?;
        let tools = Arc::new(rebuild());
        state.revision = state.revision.saturating_add(1);
        state.active = Some(Arc::clone(&tools));
        let outcome = self
            .boundary
            .send_latest(ProviderBoundaryUpdate::ToolCatalog {
                revision: state.revision,
                tools,
            });
        match outcome {
            BoundarySendOutcome::Closed => tracing::warn!(
                session_id = %self.session_id, revision = state.revision,
                "session_tool_catalog_receiver_closed"
            ),
            _ => tracing::info!(
                session_id = %self.session_id, revision = state.revision,
                ?outcome, "session_tool_catalog_published"
            ),
        }
        Some(outcome)
    }

    /// Build a projection from the same creation-time policy closure used by
    /// the engine. Consumers use this only for host-facing schemas; execution
    /// still goes through the engine's immutable request registry.
    pub fn snapshot(&self) -> Option<Arc<ToolRegistry>> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.active.clone()
    }

    /// Monotonic generation of the live catalog published at the provider
    /// boundary. Generation zero is the bound startup catalog.
    pub fn generation(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .revision
    }
}

#[cfg(test)]
mod direct_mcp_tests {
    use super::*;

    fn def(name: &str) -> rightkit_mcp::agent_mcp::McpToolDef {
        serde_json::from_value(serde_json::json!({
            "name": name, "description": "d", "input_schema": {"type": "object", "properties": {}},
        }))
        .unwrap()
    }

    #[test]
    fn direct_tools_are_registered_eager_and_obey_the_filters() {
        let defs = [def("mcp__a__one"), def("mcp__a__two")];
        let mut registry = ToolRegistry::build_default();
        register_direct_mcp_tools(
            &mut registry,
            &defs,
            false,
            None,
            &[],
            &["mcp__a__two".to_string()],
        );
        assert!(registry.get("mcp__a__one").is_some());
        assert!(
            registry.get("mcp__a__two").is_none(),
            "a denied name is not registered"
        );
        assert!(registry.is_eager_tool("mcp__a__one"));

        let mut safe = ToolRegistry::build_default();
        register_direct_mcp_tools(&mut safe, &defs, true, None, &[], &[]);
        assert!(
            safe.get("mcp__a__one").is_none(),
            "safe mode registers no MCP tool"
        );

        let mut narrowed = ToolRegistry::build_default();
        register_direct_mcp_tools(
            &mut narrowed,
            &defs,
            false,
            None,
            &["mcp__a__two".to_string()],
            &[],
        );
        assert!(narrowed.get("mcp__a__one").is_none() && narrowed.get("mcp__a__two").is_some());
    }

    #[test]
    fn deferred_mcp_tools_are_registered_but_not_eager() {
        let defs = [def("mcp__a__one")];
        let mut registry = ToolRegistry::build_default();
        register_deferred_mcp_tools(&mut registry, &defs, false, None, &[], &[]);
        assert!(registry.get("mcp__a__one").is_some());
        assert!(!registry.is_eager_tool("mcp__a__one"));

        let mut safe = ToolRegistry::build_default();
        register_deferred_mcp_tools(&mut safe, &defs, true, None, &[], &[]);
        assert!(
            safe.get("mcp__a__one").is_none(),
            "safe mode registers no MCP tool"
        );
    }
}

#[cfg(test)]
mod read_only_ceiling_tests {
    use super::*;

    fn offered(names: &[&str]) -> Vec<String> {
        let selected = names.iter().map(ToString::to_string).collect::<Vec<_>>();
        let mut registry = ToolRegistry::build_for_allowed(&selected);
        apply_read_only_ceiling(&mut registry, &selected);
        registry
            .all()
            .iter()
            .map(|tool| tool.name().to_string())
            .collect()
    }

    fn has(tools: &[String], name: &str) -> bool {
        tools.iter().any(|tool| tool == name)
    }

    #[test]
    fn a_list_without_an_editing_tool_is_given_none_by_another_name() {
        let researcher = offered(&["search", "read_file", "web", "research_report"]);
        for tool in ["file_service", "mcp_call"] {
            assert!(!has(&researcher, tool), "{tool}: {researcher:?}");
        }
        for tool in ["read_file", "search", "web_search", "todo_write"] {
            assert!(has(&researcher, tool), "{tool}: {researcher:?}");
        }
        let reviewer = offered(&["read_file", "search", "git"]);
        assert!(
            !has(&reviewer, "git_write") && has(&reviewer, "git_diff"),
            "{reviewer:?}"
        );
        let verifier = offered(&["read_file", "shell"]);
        assert!(has(&verifier, "shell"), "{verifier:?}");
    }

    #[test]
    fn a_list_with_an_editing_tool_keeps_what_it_brings() {
        let coder = offered(&["read_file", "write_file"]);
        assert!(
            has(&coder, "file_service") && has(&coder, "mcp_call"),
            "{coder:?}"
        );
    }
}

fn effective_tool_filter(
    role_allowed_tools: Option<&Vec<String>>,
    requested_allowed_tools: &[String],
    requested_disallowed_tools: &[String],
) -> Option<Vec<String>> {
    let mut selected = if let Some(role_allowed) = role_allowed_tools {
        role_allowed
            .iter()
            .filter(|tool| {
                requested_allowed_tools.is_empty()
                    || requested_allowed_tools
                        .iter()
                        .any(|allowed| allowed == *tool)
            })
            .cloned()
            .collect::<Vec<_>>()
    } else if !requested_allowed_tools.is_empty() {
        requested_allowed_tools.to_vec()
    } else {
        return None;
    };

    if !requested_disallowed_tools.is_empty() {
        selected.retain(|tool| {
            !requested_disallowed_tools
                .iter()
                .any(|denied| denied == tool)
        });
    }
    selected.sort();
    selected.dedup();
    Some(selected)
}
