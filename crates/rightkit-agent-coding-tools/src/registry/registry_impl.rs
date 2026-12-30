use super::lazy_loading::{is_core_tool, CORE_TOOL_NAMES};
use super::native_types::{
    ModelToolInterface, RegistrationScopeId, ScopedRegistrationError, ToolCapability, ToolRegistry,
};
use crate::capability::{capability_schema_digest, CapabilityDescriptor};
use crate::tool_trait::Tool;
#[cfg(feature = "host")]
use std::path::PathBuf;

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: Vec::new(),
            scope_owners: std::collections::BTreeMap::new(),
            lazy_loading: false,
            eager_tools: Vec::new(),
            model_interface: ModelToolInterface::default(),
            search_catalog: Default::default(),
        }
    }

    /// Register a tool owned by a disposable scope (EXT-001).
    ///
    /// Re-registering the same tool name under the same scope replaces it, so
    /// a reconnect produces exactly one live registration rather than a
    /// duplicate. Registering a name currently owned by a *different* scope is
    /// refused: ownership is unambiguous, and silently stealing a name would
    /// make `unload_scope` unable to guarantee full removal.
    pub fn register_scoped(
        &mut self,
        scope: &RegistrationScopeId,
        tool: Box<dyn Tool>,
    ) -> Result<(), ScopedRegistrationError> {
        let name = tool.name().to_string();
        match self.scope_owners.get(&name) {
            Some(existing) if existing != scope => {
                return Err(ScopedRegistrationError::OwnedByAnotherScope {
                    tool: name,
                    owner: existing.clone(),
                })
            }
            None if name == "exec" || self.tools.iter().any(|existing| existing.name() == name) => {
                return Err(ScopedRegistrationError::ShadowsBuiltin { tool: name })
            }
            _ => {}
        }
        self.tools.retain(|existing| existing.name() != name);
        self.tools.push(tool);
        self.scope_owners.insert(name, scope.clone());
        Ok(())
    }

    /// Drop every registration owned by `scope`. Returns how many were removed.
    ///
    /// This is the only supported unload path; it cannot leave a partially
    /// unloaded scope behind, and it never touches built-ins or other scopes.
    pub fn unload_scope(&mut self, scope: &RegistrationScopeId) -> usize {
        let owned = self
            .scope_owners
            .iter()
            .filter(|(_, owner)| *owner == scope)
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        for name in &owned {
            self.tools.retain(|tool| tool.name() != name.as_str());
            self.scope_owners.remove(name);
        }
        owned.len()
    }

    /// Tool names currently owned by `scope`, sorted.
    pub fn scope_registrations(&self, scope: &RegistrationScopeId) -> Vec<String> {
        self.scope_owners
            .iter()
            .filter(|(_, owner)| *owner == scope)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The scope owning `tool`, if it is a dynamic registration.
    pub fn owning_scope(&self, tool: &str) -> Option<&RegistrationScopeId> {
        self.scope_owners.get(tool)
    }

    /// All live scopes, sorted and deduplicated.
    pub fn live_scopes(&self) -> Vec<RegistrationScopeId> {
        let mut scopes = self.scope_owners.values().cloned().collect::<Vec<_>>();
        scopes.sort();
        scopes.dedup();
        scopes
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.push(tool);
    }

    pub fn replace(&mut self, tool: Box<dyn Tool>) {
        let name = tool.name().to_string();
        self.tools.retain(|existing| existing.name() != name);
        self.scope_owners.remove(&name);
        self.tools.push(tool);
    }

    pub fn remove(&mut self, name: &str) {
        self.tools.retain(|tool| tool.name() != name);
        self.scope_owners.remove(name);
        // Refresh the search catalog only while it is still registered —
        // rebuilding an absent tool_search would resurrect a removed tool.
        if self.has_tool_search() {
            self.register_tool_search_from_current_tools();
        }
    }

    pub fn with_lazy_loading(mut self, enabled: bool) -> Self {
        self.lazy_loading = enabled;
        self
    }

    pub fn lazy_loading_enabled(&self) -> bool {
        self.lazy_loading
    }

    pub fn is_prelude_tool(&self, name: &str) -> bool {
        !self.lazy_loading
            || is_core_tool(name)
            // Without `tool_search` the smaller block has no way back to what it leaves out.
            || (crate::harness_options::core_diet()
                && CORE_TOOL_NAMES.contains(&name)
                && !self.has_tool_search())
    }

    /// Name deferred tools whose schema ships in every request from the first turn.
    pub fn with_eager_tools(mut self, names: Vec<String>) -> Self {
        self.eager_tools = names;
        self
    }

    /// Add to the eager names (see [`Self::with_eager_tools`]) without replacing them.
    pub fn add_eager_tools(&mut self, names: impl IntoIterator<Item = String>) {
        for name in names {
            if !self.eager_tools.contains(&name) {
                self.eager_tools.push(name);
            }
        }
    }

    /// Whether `name` was named eager, so it is never withheld from the tool block.
    pub fn is_eager_tool(&self, name: &str) -> bool {
        self.eager_tools.iter().any(|eager| eager == name)
    }

    pub fn with_model_interface(mut self, interface: ModelToolInterface) -> Self {
        self.model_interface = interface;
        match interface {
            ModelToolInterface::FixedV1 => {
                self.replace(Box::new(crate::exec::ExecTool::new()));
            }
            ModelToolInterface::LegacyPromoted => {
                self.tools.retain(|tool| tool.name() != "exec");
                self.scope_owners.remove("exec");
            }
        }
        if self.has_tool_search() {
            self.register_tool_search_from_current_tools();
        }
        self
    }

    pub fn model_interface(&self) -> ModelToolInterface {
        self.model_interface
    }

    /// [`Self::with_model_interface`] with the interface chosen by
    /// [`super::lazy_loading::effective_model_interface`]: the configured one, else the host's
    /// default for `route`, else `LegacyPromoted`.
    pub fn with_route_model_interface(
        self,
        route: &str,
        configured: Option<ModelToolInterface>,
    ) -> Self {
        let interface = super::lazy_loading::effective_model_interface(route, configured);
        self.with_model_interface(interface)
    }

    pub fn capability_descriptor(&self, name: &str) -> Option<CapabilityDescriptor> {
        self.get(name).map(descriptor_for_tool)
    }

    pub fn resolve_capability(&self, id: &str, schema_digest: &str) -> Result<&dyn Tool, String> {
        let name = id
            .strip_prefix("tool:")
            .ok_or_else(|| format!("invalid capability id `{id}`: expected `tool:<name>`"))?;
        if name.is_empty() {
            return Err(format!("invalid capability id `{id}`: empty tool name"));
        }
        let tool = self
            .get(name)
            .ok_or_else(|| format!("capability `{id}` is unavailable: no live tool `{name}`"))?;
        let expected = capability_schema_digest(&tool.input_schema());
        if expected != schema_digest {
            return Err(format!(
                "stale schema digest for capability `{id}`: expected {expected}, got {schema_digest}"
            ));
        }
        Ok(tool)
    }

    pub fn capability_descriptors(&self) -> Vec<CapabilityDescriptor> {
        let mut descriptors: Vec<CapabilityDescriptor> = self
            .tools
            .iter()
            .map(|tool| descriptor_for_tool(tool.as_ref()))
            .collect();
        descriptors.sort_by(|left, right| left.id.cmp(&right.id));
        descriptors
    }

    fn register_tool_search_from_current_tools(&mut self) {
        use crate::tool_search::ToolSearchTool;

        self.tools.retain(|tool| tool.name() != "tool_search");
        self.search_catalog = Default::default();
        let tool_search = ToolSearchTool::over(
            self.search_catalog.clone(),
            self.model_interface == ModelToolInterface::FixedV1,
        );
        self.register(Box::new(tool_search));
    }

    fn has_tool_search(&self) -> bool {
        self.tools.iter().any(|tool| tool.name() == "tool_search")
    }

    /// Describe the tools for `tool_search`, once. Every way to that tool from outside this
    /// module comes through here first.
    fn fill_search_catalog(&self) {
        self.search_catalog.get_or_init(|| {
            let mut descriptors: Vec<CapabilityDescriptor> = self
                .tools
                .iter()
                .filter(|tool| tool.name() != "tool_search")
                .map(|tool| descriptor_for_tool(tool.as_ref()))
                .collect();
            descriptors.push(crate::tool_search::ToolSearchTool::self_descriptor());
            descriptors.sort_by(|left, right| left.id.cmp(&right.id));
            descriptors
        });
    }

    /// Refresh the live `tool_search` snapshot after host-owned tools have
    /// been registered. This never creates `tool_search` when it is absent.
    pub fn refresh_tool_search_catalog(&mut self) {
        if self.has_tool_search() {
            self.register_tool_search_from_current_tools();
        }
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        if name == "tool_search" {
            self.fill_search_catalog();
        }
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }

    /// The name of every registered tool, without describing any of them.
    pub fn tool_names(&self) -> impl Iterator<Item = &str> {
        self.tools.iter().map(|tool| tool.name())
    }

    pub fn all(&self) -> &[Box<dyn Tool>] {
        self.fill_search_catalog();
        &self.tools
    }

    pub fn capabilities(&self) -> Vec<ToolCapability> {
        let mut caps: Vec<_> = self
            .tools
            .iter()
            .map(|tool| ToolCapability {
                name: tool.name().to_string(),
                description: tool.description().to_string(),
                category: tool_category(tool.name()).to_string(),
                read_only: tool.is_read_only(),
                effect_class: tool.effect_class().as_str().to_string(),
                approval_class: tool.approval_class().as_str().to_string(),
            })
            .collect();
        caps.sort_by(|left, right| {
            left.category
                .cmp(&right.category)
                .then(left.name.cmp(&right.name))
        });
        caps
    }

    pub fn render_classes(&self) -> Vec<(&str, crate::registry::ToolRenderClass)> {
        self.tools
            .iter()
            .map(|tool| {
                let name = tool.name();
                (name, crate::registry::tool_render_class(name))
            })
            .collect()
    }

    /// One descriptor/factory authority for every built-in tool (CQ-16).
    /// Entries are `(registered_name, factory)` in the historical
    /// `build_default` registration order. Selection happens on names BEFORE
    /// instantiation, so a narrow session catalog (`build_for_allowed`,
    /// mobile) constructs only the tools it ships — the previous build
    /// instantiated the full ~95-tool registry and then retained the allowed
    /// names. A factory returning `None` means the tool's backing runtime is
    /// unavailable on this host: it is never registered, so it never reaches
    /// any advertising surface (capabilities, tool_search metadata, request
    /// schemas). `tool_search` is not listed here — it is generated from the
    /// registered set by `register_tool_search_from_current_tools`.
    /// `(registered_name, available_probe, factory)`. The probe answers
    /// host availability without constructing the handler: a tool whose
    /// probe fails is never registered and never reaches an advertising
    /// surface (capabilities, render classes, tool_search metadata,
    /// request schemas).
    pub(super) fn builtin_tool_factories(
    ) -> Vec<(&'static str, fn() -> bool, fn() -> Option<Box<dyn Tool>>)> {
        use crate::apply_patch::ApplyPatchTool;
        use crate::artifact_crud::{
            ArtifactCreateTool, ArtifactDeleteTool, ArtifactListTool, ArtifactReadTool,
            ArtifactUpdateTool,
        };
        use crate::async_inbox::AsyncInboxTool;
        use crate::attach_verdict::AttachVerdictTool;
        #[cfg(feature = "host")]
        use crate::browser::{
            BrowserActTool, BrowserCloseTool, BrowserConsoleTool, BrowserOpenTool, BrowserReadTool,
            BrowserScreenshotTool,
        };
        use crate::browser_fetch::BrowserFetchTool;
        use crate::cloudflare::CloudflareTool;
        use crate::context7::Context7Tool;
        use crate::dev_tunnel_proxy::DevTunnelProxyTool;
        use crate::finalize_artifact::FinalizeArtifactTool;
        use crate::flyio::FlyioTool;
        use crate::git_clone::GitCloneTool;
        use crate::git_diff::GitDiffTool;
        use crate::git_fetch::GitFetchTool;
        use crate::git_history_ops::GitHistoryOpsTool;
        use crate::git_lfs::{GitLfsFetchTool, GitLfsScanTool};
        use crate::git_merge::GitMergeTool;
        use crate::git_read::GitReadTool;
        use crate::git_write::GitWriteTool;
        use crate::github::GitHubTool;
        use crate::image_generate::ImageGenerateTool;
        use crate::read_file::ReadFileTool;
        use crate::search::SearchTool;
        use crate::sequential_thinking::SequentialThinkingTool;
        #[cfg(feature = "host")]
        use crate::shell::{PowerShellTool, ShellTool};
        use crate::spawn_subagent::SpawnSubagentTool;
        use crate::time::TimeTool;
        use crate::tunnel::TunnelTool;
        use crate::wasm_compute::WasmComputeTool;
        use crate::web_search::WebSearchTool;
        use crate::write_file::WriteFileTool;

        #[cfg(feature = "host")]
        fn media(kind: rightkit_ffmpeg::agent_media::MediaToolKind) -> Option<Box<dyn Tool>> {
            Some(Box::new(crate::media_tools::MediaTool(
                rightkit_ffmpeg::agent_media::NativeMediaTool::new(kind),
            )))
        }

        let factories: Vec<(&'static str, fn() -> bool, fn() -> Option<Box<dyn Tool>>)> = vec![
            (
                "spawn_subagent",
                || true,
                || {
                    Some(Box::new(
                        crate::tool_trait::ProcessResourceSelectorTool::new(
                            SpawnSubagentTool,
                            |args: &serde_json::Value| {
                                let external_cli = args
                                    .get("runtime")
                                    .and_then(serde_json::Value::as_object)
                                    .and_then(|runtime| runtime.get("kind"))
                                    .and_then(serde_json::Value::as_str)
                                    == Some("authenticated_cli");
                                external_cli.then_some(
                                    rightkit_agent_engine_runtime_resources::ResourceKind::ChildProcess,
                                )
                            },
                        ),
                    ))
                },
            ),
            ("read_file", || true, || Some(Box::new(ReadFileTool))),
            (
                "view_image",
                || true,
                || Some(Box::new(crate::view_image::ViewImageTool)),
            ),
            (
                "computer",
                crate::computer_use::computer_use_available,
                || Some(Box::new(crate::computer_use::ComputerUseTool)),
            ),
            ("write_file", || true, || Some(Box::new(WriteFileTool))),
            (
                "file_service",
                || true,
                || Some(Box::new(crate::file_service::FileLifecycleTool)),
            ),
            (
                "edit_file",
                || true,
                || Some(Box::new(crate::edit_file::EditFileTool)),
            ),
            (
                "multi_edit",
                || true,
                || Some(Box::new(crate::multi_edit::MultiEditTool)),
            ),
            (
                "undo_edit",
                || true,
                || Some(Box::new(crate::undo_edit::UndoEditTool)),
            ),
            ("apply_patch", || true, || Some(Box::new(ApplyPatchTool))),
            #[cfg(feature = "host")]
            ("shell", || true, || Some(Box::new(ShellTool))),
            #[cfg(feature = "host")]
            ("powershell", crate::shell::powershell_available, || {
                Some(Box::new(PowerShellTool) as Box<dyn Tool>)
            }),
            #[cfg(feature = "host")]
            (
                "ocr",
                || true,
                || media(rightkit_ffmpeg::agent_media::MediaToolKind::Ocr),
            ),
            #[cfg(feature = "host")]
            (
                "ocr_onnx",
                || true,
                || media(rightkit_ffmpeg::agent_media::MediaToolKind::OcrOnnx),
            ),
            #[cfg(feature = "host")]
            (
                "web_extract",
                || true,
                || media(rightkit_ffmpeg::agent_media::MediaToolKind::WebExtract),
            ),
            #[cfg(feature = "host")]
            (
                "media_fetch",
                || true,
                || media(rightkit_ffmpeg::agent_media::MediaToolKind::MediaFetch),
            ),
            #[cfg(feature = "host")]
            (
                "ffmpeg_extract",
                || true,
                || media(rightkit_ffmpeg::agent_media::MediaToolKind::FfmpegExtract),
            ),
            #[cfg(feature = "host")]
            (
                "get_shell_output",
                || true,
                || Some(Box::new(crate::background_shell::GetShellOutputTool)),
            ),
            #[cfg(feature = "host")]
            (
                "kill_shell",
                || true,
                || Some(Box::new(crate::background_shell::KillShellTool)),
            ),
            #[cfg(feature = "host")]
            (
                "process",
                || true,
                || Some(Box::new(crate::background_shell::ProcessTool)),
            ),
            ("search", || true, || Some(Box::new(SearchTool))),
            (
                "list_files",
                || true,
                || Some(Box::new(crate::list_files::ListFilesTool)),
            ),
            #[cfg(feature = "host")]
            (
                "lsp",
                || true,
                || {
                    Some(Box::new(crate::tool_trait::ProcessResourceTool::new(
                        crate::lsp_tool::LspTool,
                        rightkit_agent_engine_runtime_resources::ResourceKind::Lsp,
                    )))
                },
            ),
            (
                "artifact_create",
                || true,
                || Some(Box::new(ArtifactCreateTool)),
            ),
            (
                "artifact_delete",
                || true,
                || Some(Box::new(ArtifactDeleteTool)),
            ),
            (
                "artifact_list",
                || true,
                || Some(Box::new(ArtifactListTool)),
            ),
            (
                "artifact_read",
                || true,
                || Some(Box::new(ArtifactReadTool)),
            ),
            (
                "artifact_update",
                || true,
                || Some(Box::new(ArtifactUpdateTool)),
            ),
            ("async_inbox", || true, || Some(Box::new(AsyncInboxTool))),
            (
                "image_generate",
                || true,
                || Some(Box::new(ImageGenerateTool::default())),
            ),
            ("flyio", || true, || Some(Box::new(FlyioTool))),
            ("tunnel", || true, || Some(Box::new(TunnelTool::new()))),
            (
                "dev_tunnel_proxy",
                || true,
                || Some(Box::new(DevTunnelProxyTool::new())),
            ),
            (
                "wasm_compute",
                crate::wasm_compute::wasm_runtime_configured,
                || Some(Box::new(WasmComputeTool::new())),
            ),
            ("git_lfs_fetch", || true, || Some(Box::new(GitLfsFetchTool))),
            ("git_lfs_scan", || true, || Some(Box::new(GitLfsScanTool))),
            ("git_clone", || true, || Some(Box::new(GitCloneTool))),
            (
                "git_history_ops",
                || true,
                || Some(Box::new(GitHistoryOpsTool)),
            ),
            ("git_merge", || true, || Some(Box::new(GitMergeTool))),
            ("git_fetch", || true, || Some(Box::new(GitFetchTool))),
            ("git_read", || true, || Some(Box::new(GitReadTool))),
            ("git_diff", || true, || Some(Box::new(GitDiffTool))),
            ("git_write", || true, || Some(Box::new(GitWriteTool))),
            (
                "browser_fetch",
                || true,
                || Some(Box::new(BrowserFetchTool)),
            ),
            #[cfg(feature = "host")]
            ("browser_open", || true, || Some(Box::new(BrowserOpenTool))),
            #[cfg(feature = "host")]
            ("browser_read", || true, || Some(Box::new(BrowserReadTool))),
            #[cfg(feature = "host")]
            ("browser_act", || true, || Some(Box::new(BrowserActTool))),
            #[cfg(feature = "host")]
            (
                "browser_screenshot",
                || true,
                || Some(Box::new(BrowserScreenshotTool)),
            ),
            #[cfg(feature = "host")]
            (
                "browser_console",
                || true,
                || Some(Box::new(BrowserConsoleTool)),
            ),
            #[cfg(feature = "host")]
            (
                "browser_close",
                || true,
                || Some(Box::new(BrowserCloseTool)),
            ),
            (
                "research_report",
                || true,
                || Some(Box::new(crate::research_report::ResearchReportTool)),
            ),
            ("web_search", || true, || Some(Box::new(WebSearchTool))),
            (
                "attach_verdict",
                || true,
                || Some(Box::new(AttachVerdictTool)),
            ),
            (
                "finalize_artifact",
                || true,
                || Some(Box::new(FinalizeArtifactTool)),
            ),
            ("github", || true, || Some(Box::new(GitHubTool))),
            ("cloudflare", || true, || Some(Box::new(CloudflareTool))),
            (
                "sequentialthinking",
                || true,
                || Some(Box::new(SequentialThinkingTool::new())),
            ),
            ("context7", || true, || Some(Box::new(Context7Tool))),
            ("get_time", || true, || Some(Box::new(TimeTool))),
            (
                "todo_write",
                || true,
                || Some(Box::new(crate::todo_write::TodoWriteTool)),
            ),
            (
                "ask_user",
                || true,
                || Some(Box::new(crate::ask_user::AskUserTool)),
            ),
            (
                "exit_plan_mode",
                || true,
                || Some(Box::new(crate::exit_plan_mode::ExitPlanModeTool)),
            ),
            (
                "list_mcp_tools",
                || true,
                || Some(Box::new(crate::mcp_tools::ListMcpToolsTool)),
            ),
            (
                "list_mcp_sources",
                || true,
                || Some(Box::new(crate::mcp_tools::ListMcpSourcesTool)),
            ),
            (
                "mcp_call",
                || true,
                || Some(Box::new(crate::mcp_tools::McpCallTool)),
            ),
            (
                "list_mcp_resources",
                || true,
                || Some(Box::new(crate::mcp_tools::ListMcpResourcesTool)),
            ),
            (
                "read_mcp_resource",
                || true,
                || Some(Box::new(crate::mcp_tools::ReadMcpResourceTool)),
            ),
            (
                "sleep",
                || true,
                || Some(Box::new(crate::sleep_tool::SleepTool)),
            ),
            (
                "brief",
                || true,
                || Some(Box::new(crate::brief_tool::BriefTool)),
            ),
            (
                "task_create",
                || true,
                || Some(Box::new(crate::task_tools::TaskCreateTool)),
            ),
            (
                "task_update",
                || true,
                || Some(Box::new(crate::task_tools::TaskUpdateTool)),
            ),
            (
                "task_get",
                || true,
                || Some(Box::new(crate::task_tools::TaskGetTool)),
            ),
            (
                "task_list",
                || true,
                || Some(Box::new(crate::task_tools::TaskListTool)),
            ),
            (
                "task_output",
                || true,
                || Some(Box::new(crate::task_tools::TaskOutputTool)),
            ),
            (
                "task_stop",
                || true,
                || Some(Box::new(crate::task_tools::TaskStopTool)),
            ),
            (
                "notebook",
                || true,
                || Some(Box::new(crate::notebook_tool::NotebookTool)),
            ),
            (
                "workspace_checkpoint",
                || true,
                || {
                    Some(Box::new(
                        crate::workspace_checkpoint::WorkspaceCheckpointTool,
                    ))
                },
            ),
            #[cfg(feature = "host")]
            (
                "schedule_cron",
                || true,
                || Some(Box::new(crate::schedule_cron_tool::ScheduleCronTool::new())),
            ),
            #[cfg(feature = "host")]
            (
                "repl",
                || true,
                || Some(Box::new(crate::repl_tool::ReplTool::new())),
            ),
            (
                "config",
                || true,
                || Some(Box::new(crate::config_tool::ConfigTool::new())),
            ),
            (
                "recursive_fetch",
                || true,
                || Some(Box::new(crate::recursive_fetch_tool::RecursiveFetchTool)),
            ),
            (
                "send_message",
                || true,
                || Some(Box::new(crate::send_message::SendMessageTool::new())),
            ),
            (
                "invoke_skill",
                || true,
                || Some(Box::new(crate::skill_tool::SkillTool::new())),
            ),
            (
                "team_create",
                || true,
                || Some(Box::new(crate::team_tools::TeamCreateTool::new())),
            ),
            (
                "team_delete",
                || true,
                || Some(Box::new(crate::team_tools::TeamDeleteTool::new())),
            ),
            (
                "followup_subagent",
                || true,
                || Some(Box::new(crate::send_message::FollowupSubagentTool)),
            ),
            (
                "wait_for_subagents",
                || true,
                || Some(Box::new(crate::spawn_subagent::WaitForSubagentTool)),
            ),
            (
                "interrupt_subagent",
                || true,
                || Some(Box::new(crate::spawn_subagent::InterruptSubagentTool)),
            ),
            #[cfg(feature = "host")]
            (
                "worktree_enter",
                || true,
                || Some(Box::new(crate::worktree_tools::EnterWorktreeTool)),
            ),
            #[cfg(feature = "host")]
            (
                "worktree_exit",
                || true,
                || Some(Box::new(crate::worktree_tools::ExitWorktreeTool)),
            ),
        ];
        factories
    }

    /// Instantiate the selected built-ins and register `tool_search` over the
    /// resulting set. `None` selects every factory (the default catalog);
    /// `Some(permitted)` constructs only factories whose registered name is
    /// in the set — tools are never built just to be dropped.
    fn build_selected(permitted: Option<&std::collections::HashSet<String>>) -> Self {
        let mut reg = Self::new();
        for (name, available, build) in Self::builtin_tool_factories() {
            if permitted.is_none_or(|set| set.contains(name)) && available() {
                if let Some(tool) = build() {
                    reg.register(tool);
                }
            }
        }
        #[cfg(feature = "code-mode")]
        if permitted.is_none_or(|set| set.contains(crate::code_mode::RUN_PROGRAM_NAME)) {
            reg.register(Box::new(crate::code_mode::RunProgramTool::new(&reg)));
        }
        reg.register_tool_search_from_current_tools();
        reg
    }

    pub fn build_default() -> Self {
        Self::build_selected(None)
    }

    pub fn build_default_for_evaluation() -> Self {
        let mut reg = Self::build_default();
        reg.register(Box::new(crate::synthetic_output_tool::SyntheticOutputTool));
        reg.register_tool_search_from_current_tools();
        reg
    }

    #[cfg(feature = "host")]
    pub fn build_default_with_plugins(plugin_dir: impl Into<PathBuf>) -> Self {
        Self::build_with_plugins_for_session(None, plugin_dir, &[])
    }

    #[cfg(feature = "host")]
    pub fn build_for_allowed_with_plugins(
        allowed: &[String],
        plugin_dir: impl Into<PathBuf>,
    ) -> Self {
        Self::build_with_plugins_for_session(Some(allowed), plugin_dir, &[])
    }

    /// Rebuild a session catalog without changing global plugin activation.
    /// Session overrides never override the caller's tool allow-list.
    #[cfg(feature = "host")]
    pub fn build_with_plugins_for_session(
        allowed: Option<&[String]>,
        plugin_dir: impl Into<PathBuf>,
        enabled_plugins: &[String],
    ) -> Self {
        let mut reg = allowed
            .map(Self::build_for_allowed)
            .unwrap_or_else(Self::build_default);
        let permitted = allowed.map(|names| names.iter().cloned().collect());
        reg.register_plugin_tools_from_dir(plugin_dir, permitted.as_ref(), enabled_plugins);
        reg.register_tool_search_from_current_tools();
        reg
    }

    #[cfg(feature = "host")]
    fn register_plugin_tools_from_dir(
        &mut self,
        plugin_dir: impl Into<PathBuf>,
        allowed: Option<&std::collections::HashSet<String>>,
        enabled_plugins: &[String],
    ) {
        for (manifest, root) in enabled_plugin_manifests(plugin_dir.into(), enabled_plugins) {
            let entry = PathBuf::from(&manifest.entry);
            // EXT-001: every plugin's tools belong to that plugin's disposable
            // scope, so unloading the plugin can remove all of them and leave
            // nothing stale behind.
            let scope = Self::plugin_scope(&manifest.id);
            for tool_name in manifest.provides_tools {
                if allowed.map(|a| a.contains(&tool_name)).unwrap_or(true) {
                    let metadata = manifest.tools.get(&tool_name).cloned();
                    let tool = Box::new(crate::plugin_tool::PluginTool::new(
                        tool_name.clone(),
                        manifest.id.clone(),
                        root.clone(),
                        entry.clone(),
                        metadata,
                        manifest.sandbox.clone(),
                    ));
                    if let Err(error) = self.register_scoped(&scope, tool) {
                        // Refusing is correct: a plugin silently shadowing a
                        // built-in or another plugin's tool would break the
                        // total-removal guarantee that makes unload safe.
                        tracing::warn!(
                            plugin_id = %manifest.id,
                            tool = %tool_name,
                            error = %error,
                            "refused plugin tool registration"
                        );
                    }
                }
            }
        }
    }

    /// The disposable owner scope for a plugin's dynamic registrations.
    pub fn plugin_scope(plugin_id: &str) -> RegistrationScopeId {
        RegistrationScopeId::new(format!("plugin:{plugin_id}"))
    }

    /// Unload every tool a plugin registered. Returns how many were removed.
    ///
    /// EXT-001: this is the production unload path. It is total (no
    /// registration owned by the plugin survives) and idempotent, so a
    /// disable followed by a re-enable yields exactly one live registration.
    pub fn unload_plugin(&mut self, plugin_id: &str) -> usize {
        let removed = self.unload_scope(&Self::plugin_scope(plugin_id));
        // tool_search advertises the current tool set; it must not keep
        // offering tools that were just unloaded. Refresh only while it is
        // still registered — rebuilding an absent tool_search would
        // resurrect a removed tool.
        if removed > 0 && self.has_tool_search() {
            self.register_tool_search_from_current_tools();
        }
        removed
    }

    /// Drop registrations owned by plugins disabled for this scope, advancing
    /// the catalog to a generation that no longer contains them.
    pub fn unload_disabled_plugins(&mut self, disabled: &[String]) -> usize {
        disabled
            .iter()
            .map(|plugin_id| self.unload_plugin(plugin_id))
            .sum()
    }

    /// The allowed-name expansion shared by the narrow builders: the
    /// ALWAYS_ON meta set plus each alias expanded to the tool names it
    /// grants. Selection happens on this name set; instantiation follows in
    /// `build_selected`.
    pub(super) fn permitted_names_for(allowed: &[String]) -> std::collections::HashSet<String> {
        const ALWAYS_ON: &[&str] = &[
            "tool_search",
            "get_time",
            "sequentialthinking",
            "context7",
            "finalize_artifact",
            "todo_write",
            "ask_user",
            "exit_plan_mode",
            "list_mcp_tools",
            "list_mcp_sources",
            "mcp_call",
            "list_mcp_resources",
            "read_mcp_resource",
        ];
        let mut permitted: std::collections::HashSet<String> =
            ALWAYS_ON.iter().map(|s| s.to_string()).collect();
        for entry in allowed {
            match entry.as_str() {
                "git" => {
                    permitted.insert("git_read".into());
                    permitted.insert("git_diff".into());
                    permitted.insert("git_write".into());
                }
                "web" => {
                    permitted.insert("browser_fetch".into());
                    permitted.insert("web_search".into());
                }
                "browser" => {
                    permitted.insert("browser_open".into());
                    permitted.insert("browser_read".into());
                    permitted.insert("browser_act".into());
                    permitted.insert("browser_screenshot".into());
                    permitted.insert("browser_console".into());
                    permitted.insert("browser_close".into());
                }
                "write_file" => {
                    permitted.insert("write_file".into());
                    permitted.insert("edit_file".into());
                    permitted.insert("multi_edit".into());
                    permitted.insert("undo_edit".into());
                    permitted.insert("file_service".into());
                }
                "read_file" => {
                    permitted.insert("read_file".into());
                    permitted.insert("view_image".into());
                    permitted.insert("list_files".into());
                    permitted.insert("lsp".into());
                    permitted.insert("file_service".into());
                }
                "shell" => {
                    permitted.insert("shell".into());
                    permitted.insert("powershell".into());
                    permitted.insert("get_shell_output".into());
                    permitted.insert("kill_shell".into());
                    permitted.insert("task_create".into());
                    permitted.insert("task_update".into());
                    permitted.insert("task_get".into());
                    permitted.insert("task_list".into());
                    permitted.insert("task_output".into());
                    permitted.insert("task_stop".into());
                    permitted.insert("process".into());
                }
                "media" => {
                    permitted.insert("ocr".into());
                    permitted.insert("ocr_onnx".into());
                    permitted.insert("web_extract".into());
                    permitted.insert("media_fetch".into());
                    permitted.insert("ffmpeg_extract".into());
                }
                other => {
                    permitted.insert(other.to_string());
                }
            }
        }
        permitted
    }

    /// Narrow catalog: expand aliases + ALWAYS_ON into the permitted name
    /// set, then instantiate only those tools (CQ-16 — select first; the
    /// full registry is never built just to be filtered down).
    pub fn build_for_allowed(allowed: &[String]) -> Self {
        Self::build_selected(Some(&Self::permitted_names_for(allowed)))
    }

    pub fn build_for_allowed_mobile(allowed: &[String], mobile: MobileToolCapabilities) -> Self {
        // Same selection contract as `build_for_allowed`: fold the mobile
        // capability disallows out of the permitted set BEFORE instantiation.
        let mut permitted = Self::permitted_names_for(allowed);
        if !mobile.allow_ask_user_mobile {
            permitted.remove("ask_user");
        }
        if !mobile.allow_plan_review_mobile {
            permitted.remove("exit_plan_mode");
        }
        if !mobile.allow_subagents_mobile {
            permitted.remove("spawn_subagent");
        }
        if !mobile.allow_mcp_mobile {
            for name in [
                "list_mcp_tools",
                "list_mcp_sources",
                "mcp_call",
                "list_mcp_resources",
                "read_mcp_resource",
            ] {
                permitted.remove(name);
            }
        }
        if !mobile.allow_wasm_compute_mobile {
            permitted.remove("wasm_compute");
        }
        if !mobile.allow_image_generation_mobile {
            permitted.remove("image_generate");
        }
        if !mobile.allow_tunnel_mobile {
            permitted.remove("tunnel");
            permitted.remove("dev_tunnel_proxy");
        }
        if !mobile.allow_async_inbox_mobile {
            permitted.remove("async_inbox");
        }
        Self::build_selected(Some(&permitted))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MobileToolCapabilities {
    pub allow_ask_user_mobile: bool,
    pub allow_plan_review_mobile: bool,
    pub allow_subagents_mobile: bool,
    pub allow_mcp_mobile: bool,
    pub allow_wasm_compute_mobile: bool,
    pub allow_image_generation_mobile: bool,
    pub allow_tunnel_mobile: bool,
    pub allow_async_inbox_mobile: bool,
    pub fetched_resource_packs: Vec<String>,
}

impl MobileToolCapabilities {
    pub fn capabilities(&self) -> &[String] {
        &self.fetched_resource_packs
    }
}

fn descriptor_for_tool(tool: &dyn Tool) -> CapabilityDescriptor {
    let input_schema = tool.input_schema();
    CapabilityDescriptor {
        id: format!("tool:{}", tool.name()),
        name: tool.name().to_string(),
        description: tool.description().to_string(),
        schema_digest: capability_schema_digest(&input_schema),
        input_schema,
        read_only: tool.is_read_only(),
        availability: "available".to_string(),
    }
}

pub(crate) fn tool_category(name: &str) -> &'static str {
    match name {
        "read_file"
        | "view_image"
        | "write_file"
        | "edit_file"
        | "multi_edit"
        | "undo_edit"
        | "apply_patch"
        | "search"
        | "list_files"
        | "notebook"
        | "workspace_checkpoint"
        | "file_service" => "files",
        "shell" | "powershell" | "get_shell_output" | "kill_shell" | "repl" | "ocr" | "process"
        | "ocr_onnx" | "web_extract" | "media_fetch" | "ffmpeg_extract" => "execution",
        "git_read" | "git_diff" | "git_write" | "enter_worktree" | "exit_worktree" => "git",
        "browser_fetch" | "web_search" | "recursive_fetch" | "github" => "web",
        "browser_open" | "browser_read" | "browser_act" | "browser_screenshot"
        | "browser_console" | "browser_close" => "browser",
        "list_mcp_tools" | "list_mcp_sources" | "mcp_call" | "list_mcp_resources"
        | "read_mcp_resource" | "mcp_auth" => "mcp",
        "spawn_subagent" | "send_message" | "team_create" | "team_delete" | "followup_subagent"
        | "wait_for_subagents" | "interrupt_subagent" => "agents",
        "task_create" | "task_update" | "task_get" | "task_list" | "task_output" | "task_stop"
        | "todo_write" => "tasks",
        "lsp" => "code-intel",
        "invoke_skill" | "config" | "schedule_cron" | "ask_user" | "exit_plan_mode" | "brief"
        | "sleep" => "workflow",
        "tool_search" | "sequentialthinking" | "context7" | "get_time" | "exec" => "meta",
        "attach_verdict" | "finalize_artifact" | "research_report" => "verification",
        _ => "other",
    }
}

#[cfg(feature = "host")]
fn enabled_plugin_manifests(
    plugin_dir: PathBuf,
    enabled_plugins: &[String],
) -> Vec<(rightkit_agent_plugins::PluginManifest, PathBuf)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(plugin_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let root = entry.path();
        if !root.is_dir() {
            continue;
        }
        let manifest_path = root.join("plugin.json");
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(manifest) = rightkit_agent_plugins::PluginManifest::from_json(&raw) else {
            continue;
        };
        if manifest.enabled || enabled_plugins.contains(&manifest.id) {
            out.push((manifest, root));
        }
    }
    out
}

/// Static capability metadata for every catalog tool: the authority
/// for metadata-only queries so they never construct a handler.
/// Drift-guarded by metadata_table_matches_constructed_tools.
/// (name, description, read_only)
pub(crate) const BUILTIN_CAPABILITY_META: &[(&str, &str, bool)] = &[
    ("apply_patch", crate::apply_patch::APPLY_PATCH_DESCRIPTION, false),
    ("artifact_create", "Create a new first-class artifact (independent of the transcript) with an initial content version. Returns the artifact's id, which artifact_read/artifact_update/artifact_delete take.", false),
    ("artifact_delete", "Delete an artifact by id. Moves it to a workspace-local trash directory rather than removing it outright, mirroring FileService's file-delete trash convention.", false),
    ("artifact_list", "List artifacts in the current workspace, optionally filtered by session_id or kind.", true),
    ("artifact_read", "Read an artifact's current metadata and content by id.", true),
    ("artifact_update", "Update an artifact's content, creating a new version. Rejects the write if expected_version no longer matches the artifact's current version (someone else edited it since it was last read), and separately rejects it if the on-disk content changed underneath the version guard.", false),
    ("ask_user", "Block and ask operator a structured question (1-4 questions, 2-4 options each; multiSelect for multi-choice). Use only for operator decisions, not facts you can find. Fail: headless/no questioner driver.", true),
    ("async_inbox", "Read or acknowledge messages that arrived for this session outside the live turn \u{2014} completed background work, deferred tool-call resolutions, webhook or callback events. Read returns the oldest pending messages first (bounded, default 20) without removing them; acknowledge removes every pending message through one returned id.", true),
    ("attach_verdict", "Attach trust verdict (approved/rejected) to artifact with reasoning + confidence [0-1]. Fail: no trust store or artifact not found.", false),
    ("brief", "Produce concise briefing summary of context text: first sentence per paragraph + key lines (- or * prefix). Returns markdown summary. Fail: context field missing.", true),
    ("browser_act", "Act on an open browser session: click, type, press a key, navigate, scroll, wait for an element to appear, choose a dropdown option, hover, or go back/forward/reload. Get selectors from browser_read first. Returns the page state after the action, flagging any console errors it triggered. Fail: unknown session, or no element matches the selector.", false),
    ("browser_close", "Close a browser session and shut down its Chrome process. Call this when done \u{2014} an open session holds a real browser.", true),
    ("browser_console", "Read everything an open browser session has logged since it opened \u{2014} console output and uncaught exceptions. This is where a broken frontend actually tells you what is wrong. Fail: unknown session id.", true),
    ("browser_fetch", "Fetch a URL and extract readable text (title+body). tier='auto' (default) tries plain HTTP, retries with stealth headers, then falls back to JS rendering if the site blocks both. tier='native' stops at HTTP; tier='js' renders JavaScript via TinyFish (needs a TinyFish key). Fail: network error, SSRF-guarded host, or a site that blocks every tier. This tool reads pages \u{2014} it cannot click, type, or run a browser session.", true),
    ("browser_open", "Open a real Chrome browser at a URL and return a session id. Use this to look at a running app \u{2014} including a local dev server (http://localhost:5173) \u{2014} then drive it with browser_read, browser_act, browser_screenshot, and browser_console. Close it with browser_close when done. To reuse the user's signed-in session, pass `consent` with the id of a consent the user already granted (you cannot grant one); the page then runs on a private copy of their profile, limited to the domains they consented to. Fail: no Chrome or Edge installed, the URL does not load, or the consent is unknown, revoked, expired or does not cover the URL.", false),
    ("browser_read", "Read what an open browser session is currently showing: the rendered page text, and every interactive element with the CSS selector needed to act on it. Pass those selectors to browser_act. Fail: unknown session id.", true),
    ("browser_screenshot", "Capture what an open browser session looks like right now, as a PNG you can see. Use it to check layout, styling, and visual regressions \u{2014} things page text cannot tell you. Fail: unknown session id.", true),
    ("cloudflare", "Cloudflare account API: inspect Pages, R2 & Workers; upload one workspace file to R2; retry/rollback Pages deployments; trigger an existing Workers Build. Uses host-stored OAuth/API-token credentials. Git-linked Pages/Workers deploy automatically after git push.", false),
    ("computer", "Operate the desktop: take a screenshot, move the pointer, click, type text, press keys or scroll. Coordinates are screen pixels from the top-left, as seen in the latest screenshot. Every action returns a fresh screenshot. Actions other than screenshot need approval.", false),
    ("config", "Read/set/list daemon config keys. Ops: get(key), set(key, value), list(). Returns JSON values. Fail: key not found (get), invalid key format (set).", false),
    ("context7", "Fetch up-to-date library documentation from context7.com. Use 'resolve-library-id' first to find the library's context7 ID, then 'get-library-docs' to retrieve focused docs. Always use this before answering questions about library APIs, configuration options, or version-specific behaviour.", true),
    ("dev_tunnel_proxy", "Expose a local development server through a registered tunnel provider and return the provider's public handle.", false),
    ("edit_file", "Replace exact substring in a file. Hashline-prefixed old_string values from read_file are validated against their original line anchors and stale anchors are rejected with fresh anchors. Plain old_string must be unique unless replace_all=true.", false),
    ("exit_plan_mode", "Present your implementation plan and ask the operator to approve leaving Plan mode so you can start making changes. Call this only after you've finished researching and have a concrete plan.", true),
    ("ffmpeg_extract", "Run ffmpeg to extract a clip, audio stream, frames, or another derived media file.", false),
    ("file_service", "Typed workspace filesystem lifecycle: stat, mkdir, copy, move, trash/delete, or conflict-checked batch. Canonical path, symlink, overwrite, receipt, and workspace-boundary checks apply.", false),
    ("finalize_artifact", "Mark an artifact as finalized (shippable). Only valid in trust-gated mode.", false),
    ("flyio", "Fly.io Machines API: list apps/machines in the user's own Fly org, create or resume a user-owned Machine backed by a persistent Volume, stop/destroy a Machine, and list/create Volumes. Uses a host-stored, user-supplied Fly.io API token. No Agent account, proxy, or control plane is involved; all Fly spend and ownership stay in the user's Fly.io account.", false),
    ("followup_subagent", "Steer an already-running subagent with a new instruction instead of spawning a fresh child. Addressed by agent id or `parent/child` agent path; delivered through the same live message channel as send_message.", false),
    ("interrupt_subagent", "Cancel one running subagent (and only that subagent's subtree) by agent id or `parent/child` agent path. Sibling children are unaffected.", false),
    ("wait_for_subagents", "Block until every named subagent reaches a terminal status (completed, failed, or cancelled), or until an optional timeout elapses. Accepts bare child agent ids or `parent/child` agent paths.", false),
    ("get_shell_output", "Return output from a background shell started with shell(run_in_background=true), along with its run status and typed exit status. By default returns only output produced since the last check; pass `since` (absolute byte offset) to re-read from an offset. Output per call is bounded by `max_bytes`; `next_offset` and `more` tell you how to continue.", true),
    ("get_time", "Current time/date, timezone conversion (IANA names like America/New_York, Asia/Tokyo, UTC or offset like +05:30), and duration calc. Operations: current_time, convert (ISO 8601), diff.", true),
    ("git_clone", "Clone an exact HTTPS repository URL into an empty app-owned workspace directory, with progress, cancellation, and cleanup of the partial clone on failure. Force and non-HTTPS remotes are refused.", false),
    ("git_diff", "Unified diff of working tree (or staged with staged=true) vs HEAD (max 100KB). Fail: not a git repo.", true),
    ("git_fetch", "Authenticated, cancellable Git fetch that updates remote-tracking refs only. Never touches the working tree, index, or HEAD.", false),
    ("git_history_ops", "Guarded Git stash (save/pop/apply/drop/list), revert, tag create/delete, and paged commit history/detail, scoped to an exact repository with machine-readable approval/effect receipts.", false),
    ("git_lfs_fetch", "Fetch exact, named Git LFS objects (by pointer path) up to a caller-declared byte ceiling. Refuses to run if the named objects' declared sizes exceed max_bytes, and never performs an unbounded whole-repo LFS pull.", false),
    ("git_lfs_scan", "Read-only: list Git LFS pointer files tracked at HEAD (oid, declared size, path). Performs no network access and downloads nothing.", false),
    ("git_merge", "Guarded Git merge/rebase with explicit conflict surfacing \u{2014} conflicts are always listed by path and stage, never auto-resolved. Supports ours/theirs/manual resolution per file, continue, and abort.", false),
    ("git_read", "Typed, read-only Git status/log/show/blame/branch operations scoped to an exact repository, ref, and path.", true),
    ("git_write", "Guarded Git stage, commit, and push with exact repository/path/ref/remote inputs and machine-readable approval/effect receipts. Force and wildcard pushes are refused.", false),
    ("github", "GitHub API (forge-aware, GitHub App installation-token compatible): list_prs, get_file, add_comment, get_pr_files, get_pr_comments, get_pr_review_comments, get_repo, get_branch, list_branches, get_commit, list_commits, list_issues, get_issue, list_releases, get_pr, get_pr_diff, resolve_pr_for_branch, create_pr, update_pr, set_pr_draft, add_review_comment, submit_review, resolve_review_thread, merge_pr, get_combined_status, get_check_runs, list_issue_comments. Supports forge=github (default) and base_url override for GHES. Requires github_token config (PAT or ghs_ installation token). Mutating actions (create_pr, update_pr, set_pr_draft, add_comment, add_review_comment, submit_review, resolve_review_thread, merge_pr) require confirm=true and will not execute otherwise. merge_pr additionally requires an explicit merge_method. Fail: no token, unsupported forge, missing confirmation, or API error.", false),
    ("image_generate", "Generate images through the agent's dedicated image-model catalog. Requires a configured image-provider account; image models never use chat completion routes.", false),
    ("invoke_skill", if cfg!(feature = "host") { "Invoke a named skill by slug. Reads the skill definition from $RIGHTKIT_SKILLS_DIR/<slug>.md or ~/.rightkit/skills/<slug>.md and returns its content for the agent to act on. Returns 'Skill not found: {slug}' if missing." } else { "Invoke a named skill by slug. Reads the skill definition from ~/.rightkit/skills/<slug>.md and returns its content for the agent to act on. Returns 'Skill not found: {slug}' if missing." }, true),
    ("kill_shell", "Terminate a background shell started with shell(run_in_background=true).", false),
    ("list_files", "List workspace files (gitignore-aware, default 500, hard max 5000). Bare glob '*.rs' matches filename; path glob 'src/**/*.rs' matches full path. Fail: path escapes workspace root.", true),
    ("list_mcp_resources", "List the resources available from a configured MCP server. Use read_mcp_resource to fetch the content of a specific resource by URI.", true),
    ("list_mcp_sources", "Report the state of each MCP tool source in this session: ready, no-tools, needs-auth (sign-in required), failed, or pending (still starting or not connected yet), with the tool count. It reads state the session already holds; it does not start a server, call a tool, or show a URL, header or token. Use it to tell a server that is not connected from one that has no tools. Call list_mcp_tools for the tools themselves.", true),
    ("list_mcp_tools", "List the tools available from configured MCP servers, with their qualified names and descriptions. Call mcp_call to invoke one.", true),
    ("lsp", "Semantic code navigation. Ops: status, workspace_symbols(query), goto_definition(path,line,character), references(path,line,character), hover(path,line,character), diagnostics(path). Reuses one live language server per workspace. Definition and hover can use a local fallback; workspace symbols, references and diagnostics require a real server. Line is 1-based to match read_file output.", true),
    ("mcp_call", "Invoke a tool on a configured MCP server by its qualified name (mcp__server__tool). Use list_mcp_tools first to discover names and schemas.", false),
    ("media_fetch", "Run yt-dlp to fetch media or media metadata from a URL.", false),
    ("multi_edit", "Apply multiple edits atomically to one file. Edits array: each {old_string, new_string, replace_all?} runs on prior result. Hashline-prefixed old_string values from read_file are validated against their line anchors. All succeed or none written.", false),
    ("notebook", "Cell-aware .ipynb editing. Legacy mode uses path/operation/index/kind/source; Claude-compatible mode uses notebook_path/cell_id/new_source/cell_type/edit_mode (replace, insert, delete). Preserves nbformat.", false),
    ("ocr", "Run Tesseract OCR on an image/PDF page via the installed tesseract binary.", false),
    ("ocr_onnx", "In-process OCR using the operating system's own text-recognition framework (Apple Vision on macOS, Windows.Media.Ocr on Windows). No models to download or bundle. This is the default OCR backend; use the ocr tool only if you specifically need Tesseract. Name retained for tool-contract stability \u{2014} it no longer uses ONNX.", false),
    ("powershell", "Execute a PowerShell command in the workspace using powershell on Windows or pwsh elsewhere. Uses the same destructive guard, permission checks, timeout, output limit, and background-shell support as shell.", false),
    ("process", "List/get/output/input/stop/reattach daemon-owned process handles with bounded output and typed exit state.", false),
    ("read_file", "Read file content with hashline prefixes (e.g., '     1:a3f: fn main() {'). Use offset/limit to page through large files (default cap: 2000 lines). Fail: passes absolute path outside workspace root, or path climbs with ../ past root.", true),
    ("read_mcp_resource", "Read a resource from a configured MCP server by URI. Use list_mcp_resources to discover available URIs first.", true),
    ("recursive_fetch", "Crawl a URL and follow same-origin links breadth-first. Returns {url, text}[] up to max_depth and max_pages. Fail: invalid URL, max exceeded, network error.", true),
    ("repl", "Evaluate code snippets in persistent REPL sessions. Ops: start(language), eval(session_id, code), status([session_id]), reset(session_id), close(session_id). Languages: only runtimes resolvable on this host are advertised (python, node). Fail: unsupported language, session not found.", false),
    ("research_report", "Finalize a deep-research run into a cited markdown report. Provide title, an optional summary, sections [{heading, body}] whose bodies cite sources inline as [1], [2]\u{2026}, and sources [{title, url, note?}]. Returns the rendered report; write it to a file or finalize it as an artifact. Cite every non-obvious claim.", true),
    ("schedule_cron", "Register/list/cancel durable cron-style scheduled prompt records in .rightkit/schedules.json. Ops: register(cron_expr, prompt), list(), cancel(id). Cron: '*/5 * * * *' = every 5min; '0 9 * * *' = 9am daily. The daemon runner claims due records once per minute and submits prompts into schedule-<id> sessions. Fail: invalid cron syntax.", false),
    ("search", "Search files for regex pattern with bounded streaming byte I/O; respects .gitignore. Modes: 'content' (lines, default), 'files_with_matches' (paths), 'count' (per-file). Returns execution/evidence output only: Agent performs no semantic ranking or context admission. Returns explicit Complete/Truncated/Cancelled/Deadline status and a continuation cursor when resumable.", true),
    ("send_message", if cfg!(feature = "host") { "Send a message to a specific session or broadcast to all. Writes the message to the messages drop-dir ($RIGHTKIT_MESSAGES_DIR or ~/.rightkit/messages) as a JSON file for the daemon to forward. Returns confirmation with the target." } else { "Send a message to a specific session or broadcast to all. Writes the message to the messages drop-dir (~/.rightkit/messages) as a JSON file for the daemon to forward. Returns confirmation with the target." }, false),
    ("sequentialthinking", "Step-by-step reasoning chain (use for complex analysis). Each call adds one thought; revise or branch earlier ones. Final thought: nextThoughtNeeded=false.", true),
    ("shell", "Execute shell command; returns stdout+stderr combined (30s timeout, max 50KB). use run_in_background=true for dev servers/watchers (returns shell_id to poll). Fail: command blocked by destructive guard (rm -rf, format disk) or permission denied.", false),
    ("sleep", "Sleep for N milliseconds (capped at 60s). Returns elapsed time. Use for timing, polling, test delays. Fail: duration > 60000ms.", true),
    ("spawn_subagent", "Spawn a specialist sub-agent to handle a specific task. The sub-agent runs to completion and returns its final response. Use when delegating a focused subtask to a role like 'challenger', 'designer', or 'lens'.", false),
    ("task_create", "Create a durable background task record. If `command` is provided, starts it with the background shell runner and returns both task_id and shell_id. If `kind` is `local_agent`, delegates the task to a configured sub-agent role and stores the result.", false),
    ("task_get", "Return one durable task record by id.", true),
    ("task_list", "List durable task records for the current workspace.", true),
    ("task_output", "Return output for a task. For shell-backed tasks, polls the background shell and appends new output to the task record.", false),
    ("task_stop", "Stop an active shell-backed task. Non-shell records are not mutated; use task_update for manual lifecycle changes.", false),
    ("task_update", "Update a durable task record's title, state, done_when, assigned_role, category, or appended output.", false),
    ("team_create", "Create an agent team configuration file at ~/.rightkit/teams/<name>.toml. Defines a named group of agent roles that can be spawned together. Returns 'Team created: {name}' on success.", false),
    ("team_delete", "Delete an agent team configuration file at ~/.rightkit/teams/<name>.toml. Returns 'Team deleted: {name}' on success or an error if not found.", false),
    ("todo_write", "Record and update your task list for the current work. Call this at the start of any multi-step task and after each step completes. Pass the COMPLETE list every time \u{2014} it replaces the previous list. Each item has `content` (imperative, e.g. 'Add the login route'), `status` (pending | in_progress | completed), and optional `activeForm` (present continuous, e.g. 'Adding the login route'). Keep exactly one item in_progress at a time. Mark an item completed the moment it is done \u{2014} don't batch completions.", true),
    ("tool_search", "Discover available tools with a ranked shortlist from case-insensitive substring matching over tool names and descriptions.", true),
    ("tunnel", "Optional, guarded exposure of a local host:port over an external tunnel provider. Lists providers, stores a managed token, and starts/stops/checks a public exposure. Exposure never survives the session that opened it unless keep_alive is set.", false),
    ("undo_edit", "Restore file to its snapshot before the most recent edit (edit_file/write_file/multi_edit). Fail: no edit history for this file, or (when target_receipt_id is given) a later conflicting effect has already landed on this path.", false),
    ("view_image", "Load a local image file and render it as an inline image in the transcript. Takes a path (relative to workspace or absolute within workspace). Supports PNG, JPEG, GIF, WebP, BMP, SVG, TIFF, ICO. The image must be under the workspace root; read-deny glob rules apply.", true),
    ("wasm_compute", "Run a module under explicit memory, fuel/step, and wall-clock bounds; unavailable when no WASM runtime is configured.", false),
    ("web_extract", "Run an installed web extraction/scraping CLI against a URL and return its output.", false),
    ("web_search", "Search the web via keyless DuckDuckGo by default, or configured Brave/Tavily/Exa/TinyFish (default 10 results, max 20). Returns title+snippet+url.", true),
    ("workspace_checkpoint", "Whole-workspace snapshot/restore via a private git index: create(label?) snapshots every tracked file, ignored or not, and every untracked file that is not ignored into a write-tree/commit-tree object without moving HEAD; restore(checkpoint_id) transactionally re-applies a prior snapshot (validated fully in memory before any file is touched); list() enumerates snapshots. The oldest automatic ones are removed beyond 200 snapshots or 2 GiB. Fail: not a git repo, unknown checkpoint_id, corrupt tree.", false),
    ("worktree_enter", "Create a git worktree for a branch, enabling isolated work without switching branches. Runs `git worktree add {path} {branch}`. Uses a temp dir if no path given. Returns the worktree path.", false),
    ("worktree_exit", "Remove a git worktree at the given path. Runs `git worktree remove {path}`. Returns 'Worktree removed: {path}' on success.", false),
    ("write_file", "Write content to a file (creates or overwrites). Auto-creates parent directories. Fail if path escapes workspace or permission denied.", false),
];

/// Names currently advertised on this host: available builtin descriptors
/// plus the generated `tool_search` catalog tool. An unavailable runtime
/// (powershell off-Windows, unconfigured WASM) advertises nothing.
fn advertised_builtin_names() -> std::collections::HashSet<&'static str> {
    let mut names: std::collections::HashSet<&'static str> = ToolRegistry::builtin_tool_factories()
        .into_iter()
        .filter(|(_, available, _)| available())
        .map(|(name, _, _)| name)
        .collect();
    names.insert("tool_search");
    names
}

/// The descriptions of the tools whose text changed with the newer host options (read-before-edit
/// rules, tolerant edits, full git write set, search status), listed by
/// `default_tool_capabilities` with `tool_options::set_capability_catalog_newer`.
const NEWER_CAPABILITY_DESCRIPTIONS: &[(&str, &str)] = &[
    ("edit_file", "Replace exact substring in a file. An exact old_string match needs no prior read. An inexact (tolerant) match needs the whole file read with read_file first. Hashline-prefixed old_string values from read_file are validated against their original line anchors and stale anchors are rejected with fresh anchors. Plain old_string must be unique unless replace_all=true. With no exact match, a whitespace- or punctuation-tolerant match is used and the result says so. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim."),
    ("git_write", "Guarded Git mutations (stage, unstage, discard, commit, push, init, set_remote, branch_create, branch_switch, branch_delete) with exact repository/path/ref/remote inputs and machine-readable approval/effect receipts. Destructive: discard overwrites the working-tree files at the given paths with their staged content, permanently losing uncommitted edits; branch_delete with force deletes an unmerged branch. Force and wildcard pushes are refused."),
    ("multi_edit", "Apply multiple edits atomically to one file. An exact old_string match needs no prior read. An inexact (tolerant) match needs the whole file read with read_file first. Edits array: each {old_string, new_string, replace_all?} runs on prior result. Hashline-prefixed old_string values from read_file are validated against their line anchors. With no exact match for an old_string, a whitespace- or punctuation-tolerant match is used. Newlines in new_string become CRLF where the matched text or the whole file uses CRLF; otherwise new_string is written verbatim. All succeed or none written."),
    ("read_file", "Read file content with hashline prefixes (e.g., '     1:a3f: fn main() {'). Each call returns at most 2000 lines or 128 KB; for a larger file page with offset/limit (limit up to 2000), starting at line 1 and continuing from the offset the result names. Reading every range from line 1 to the end counts as reading the whole file. A path must resolve inside the workspace root: an absolute path inside it works, one outside it, or one that climbs with ../ past the root, fails."),
    ("search", "Search file contents for a regex; respects .gitignore. Modes: 'content' (matching lines, default), 'files_with_matches' (paths only), 'count' (per-file). Matches only, no ranking. Says whether the search was Complete, Truncated, Cancelled or hit its deadline, with a continuation cursor when it can resume. If it truncates, narrow the pattern or the glob, or use files_with_matches."),
    ("write_file", "Write content to a file (creates or overwrites). Auto-creates parent directories. Overwriting an existing file requires a complete read_file of it in this session first; otherwise it is refused. Fail if path escapes workspace or permission denied."),
];

/// The catalog text for `name`: the table's own, or with `tool_options::set_capability_catalog_newer`
/// the newer text of the tools that have one; `tool_search` always carries the description in
/// effect (`tool_search::tool_search_description`). The state folder, environment prefix and
/// application name in the text are the host's.
fn capability_description(name: &str, table: &str) -> String {
    let text = if name == "tool_search" {
        crate::tool_search::tool_search_description()
    } else if crate::tool_options::capability_catalog_newer() {
        NEWER_CAPABILITY_DESCRIPTIONS
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map_or(table, |(_, newer)| *newer)
    } else {
        table
    };
    let mut text = text.replace(
        "~/.rightkit/",
        &format!("~/{}/", rightkit_agent_config::state_dir_name()),
    );
    text = text.replace(
        " .rightkit/",
        &format!(" {}/", rightkit_agent_config::state_dir_name()),
    );
    text = text.replace(
        "$RIGHTKIT_",
        &format!("${}_", rightkit_agent_config::env_prefix()),
    );
    if crate::tool_options::skills_dir_env_disabled() {
        // The host turned the `SKILLS_DIR` read off: the description names no such variable.
        text = text.replace(
            &format!(
                "${}_SKILLS_DIR/<slug>.md or ",
                rightkit_agent_config::env_prefix()
            ),
            "",
        );
    }
    let app = rightkit_agent_config::app_name();
    text = text.replace("No Agent account", &format!("No {app} account"));
    text = text.replace("Agent performs no", &format!("{app} performs no"));
    if app == rightkit_agent_config::APP_NAME {
        return text;
    }
    text.replace(
        "through the agent's dedicated image-model catalog",
        &format!("through {app}'s dedicated image-model catalog"),
    )
}

/// Metadata-only view of the default tool catalog. Frontends consume this
/// instead of constructing the executable registry authority themselves —
/// it is answered from `BUILTIN_CAPABILITY_META`, so no tool handler is
/// instantiated for a capability listing.
pub fn default_tool_capabilities() -> Vec<ToolCapability> {
    let advertised = advertised_builtin_names();
    // Effect and approval class come from the tool itself. The factories build the same unit
    // handlers the registry holds; none of them is run.
    let classes: std::collections::HashMap<&'static str, (String, String)> =
        ToolRegistry::builtin_tool_factories()
            .into_iter()
            .filter(|(_, available, _)| available())
            .filter_map(|(name, _, factory)| {
                factory().map(|tool| {
                    (
                        name,
                        (
                            tool.effect_class().as_str().to_string(),
                            tool.approval_class().as_str().to_string(),
                        ),
                    )
                })
            })
            .collect();
    let mut caps: Vec<_> = BUILTIN_CAPABILITY_META
        .iter()
        .filter(|(name, _, _)| advertised.contains(name))
        .map(|(name, description, read_only)| {
            let (effect_class, approval_class) = classes.get(name).cloned().unwrap_or_else(|| {
                // Generated tools such as `tool_search` have no factory.
                let effect = rightkit_agent_policy::effect_class_for_tool(name, None, *read_only);
                (
                    effect.as_str().to_string(),
                    effect.approval_class().as_str().to_string(),
                )
            });
            ToolCapability {
                name: (*name).to_string(),
                description: capability_description(name, description),
                category: tool_category(name).to_string(),
                read_only: *read_only,
                effect_class,
                approval_class,
            }
        })
        .collect();
    caps.sort_by(|left, right| {
        left.category
            .cmp(&right.category)
            .then(left.name.cmp(&right.name))
    });
    caps
}

/// Metadata-only default render classes with owned names so presentation
/// adapters never need to retain or construct the executable ToolRegistry.
/// Order matches `ToolRegistry::render_classes` on a default build:
/// descriptor-table order, with the generated `tool_search` last.
pub fn default_tool_render_classes() -> Vec<(String, crate::registry::ToolRenderClass)> {
    let mut classes: Vec<(String, crate::registry::ToolRenderClass)> =
        ToolRegistry::builtin_tool_factories()
            .into_iter()
            .filter(|(_, available, _)| available())
            .map(|(name, _, _)| (name.to_string(), crate::registry::tool_render_class(name)))
            .collect();
    classes.push((
        "tool_search".to_string(),
        crate::registry::tool_render_class("tool_search"),
    ));
    classes
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod apply_patch_catalog_tests {
    #[test]
    fn the_catalog_carries_the_apply_patch_description_with_its_example() {
        let row = super::BUILTIN_CAPABILITY_META
            .iter()
            .find(|(name, _, _)| *name == "apply_patch")
            .expect("apply_patch row");
        assert_eq!(row.1, crate::apply_patch::APPLY_PATCH_DESCRIPTION);
        assert!(row.1.contains("Example:\n*** src/greet.py"));
    }
}

#[cfg(test)]
mod mobile_capability_gate_tests {
    use super::*;

    fn allowed_with_gated_names() -> Vec<String> {
        vec![
            "ask_user".to_string(),
            "exit_plan_mode".to_string(),
            "spawn_subagent".to_string(),
            "list_mcp_tools".to_string(),
            "mcp_call".to_string(),
            "list_mcp_resources".to_string(),
            "read_mcp_resource".to_string(),
            "wasm_compute".to_string(),
            "image_generate".to_string(),
            "tunnel".to_string(),
            "async_inbox".to_string(),
        ]
    }

    fn has(reg: &ToolRegistry, name: &str) -> bool {
        reg.get(name).is_some()
    }

    #[test]
    fn mobile_registry_withholds_gated_tools_by_default() {
        let reg = ToolRegistry::build_for_allowed_mobile(
            &allowed_with_gated_names(),
            MobileToolCapabilities::default(),
        );
        assert!(!has(&reg, "ask_user"));
        assert!(!has(&reg, "exit_plan_mode"));
        assert!(!has(&reg, "spawn_subagent"));
        assert!(!has(&reg, "list_mcp_tools"));
        assert!(!has(&reg, "mcp_call"));
        assert!(!has(&reg, "list_mcp_resources"));
        assert!(!has(&reg, "read_mcp_resource"));
        assert!(!has(&reg, "wasm_compute"));
        assert!(!has(&reg, "image_generate"));
        assert!(!has(&reg, "tunnel"));
        assert!(!has(&reg, "async_inbox"));
        assert!(!has(&reg, "sftp_workspace"));
        assert!(!has(&reg, "tts"));
    }

    #[test]
    fn ask_user_flag_alone_only_admits_ask_user() {
        let caps = MobileToolCapabilities {
            allow_ask_user_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "ask_user"));
        assert!(!has(&reg, "exit_plan_mode"));
        assert!(!has(&reg, "spawn_subagent"));
        assert!(!has(&reg, "mcp_call"));
    }

    #[test]
    fn plan_review_flag_alone_only_admits_exit_plan_mode() {
        let caps = MobileToolCapabilities {
            allow_plan_review_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "exit_plan_mode"));
        assert!(!has(&reg, "ask_user"));
        assert!(!has(&reg, "spawn_subagent"));
        assert!(!has(&reg, "mcp_call"));
    }

    #[test]
    fn subagents_flag_alone_only_admits_spawn_subagent() {
        let caps = MobileToolCapabilities {
            allow_subagents_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "spawn_subagent"));
        assert!(!has(&reg, "ask_user"));
        assert!(!has(&reg, "exit_plan_mode"));
        assert!(!has(&reg, "mcp_call"));
    }

    #[test]
    fn mcp_flag_admits_the_full_mcp_quartet_only() {
        let caps = MobileToolCapabilities {
            allow_mcp_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "list_mcp_tools"));
        assert!(has(&reg, "mcp_call"));
        assert!(has(&reg, "list_mcp_resources"));
        assert!(has(&reg, "read_mcp_resource"));
        assert!(!has(&reg, "ask_user"));
        assert!(!has(&reg, "exit_plan_mode"));
        assert!(!has(&reg, "spawn_subagent"));
    }

    #[test]
    fn every_built_in_tool_states_what_it_acts_on() {
        let missing: Vec<String> = ToolRegistry::builtin_tool_factories()
            .into_iter()
            .flat_map(|(name, _, factory)| {
                let schema = factory()
                    .map(|tool| tool.input_schema())
                    .unwrap_or_default();
                crate::tool_statement::unstated(name, &schema)
            })
            .collect();
        assert!(missing.is_empty(), "add to tool_statement.rs: {missing:?}");
    }

    /// Auto-safe mode allows a call whose class is not known, so a tool that runs what the model
    /// wrote must have a class for such a call.
    #[test]
    fn every_built_in_tool_that_runs_a_command_has_a_class_that_is_judged() {
        use rightkit_agent_policy::CapabilityClass::{Media, ProcessControl, Shell};
        let calls = [
            ("shell", serde_json::json!({"command": "x"})),
            ("powershell", serde_json::json!({"command": "x"})),
            ("task_create", serde_json::json!({"command": "x"})),
            (
                "schedule_cron",
                serde_json::json!({"operation": "register", "mode": "scriptOnly", "prompt": "x"}),
            ),
            (
                "repl",
                serde_json::json!({"operation": "eval", "code": "x"}),
            ),
            (
                "process",
                serde_json::json!({"operation": "input", "input": "x"}),
            ),
            ("ocr", serde_json::json!({"binary": "x"})),
            ("web_extract", serde_json::json!({"binary": "x"})),
            ("media_fetch", serde_json::json!({"binary": "x"})),
            ("ffmpeg_extract", serde_json::json!({"binary": "x"})),
        ];
        // The engine judges each call that a program makes, not the program.
        let programs = ["exec", "run_program"];
        for (name, _, factory) in ToolRegistry::builtin_tool_factories() {
            let Some(tool) = factory() else { continue };
            let Some((_, args)) = calls.iter().find(|(known, _)| *known == name) else {
                assert!(
                    programs.contains(&name) || !crate::tool_statement::runs_commands(name),
                    "{name}: add a call that runs a command to this test"
                );
                continue;
            };
            let stated = crate::tool_statement::state(name, args).unwrap();
            assert_eq!(stated.commands, ["x"], "{name}");
            let class = tool.capability_class_for(args).or(tool.capability_class());
            assert!(
                matches!(class, Some(Shell | ProcessControl | Media)),
                "{name}: {class:?}"
            );
        }
    }

    #[test]
    fn all_flags_on_admits_every_gated_tool() {
        let caps = MobileToolCapabilities {
            allow_ask_user_mobile: true,
            allow_plan_review_mobile: true,
            allow_subagents_mobile: true,
            allow_mcp_mobile: true,
            allow_wasm_compute_mobile: true,
            allow_image_generation_mobile: true,
            allow_tunnel_mobile: true,
            allow_async_inbox_mobile: true,
            fetched_resource_packs: Vec::new(),
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        for name in [
            "ask_user",
            "exit_plan_mode",
            "spawn_subagent",
            "list_mcp_tools",
            "mcp_call",
            "list_mcp_resources",
            "read_mcp_resource",
            "image_generate",
            "tunnel",
            "async_inbox",
        ] {
            assert!(
                has(&reg, name),
                "{name} should be present when its flag is on"
            );
        }
        // The wasm flag admits the name into the permitted set, but the
        // availability probe still withholds it — no WASM runtime is packaged.
        assert!(
            !has(&reg, "wasm_compute"),
            "admitted-but-unconfigured WASM stays unregistered"
        );
    }

    #[test]
    fn wasm_compute_flag_admits_name_but_unconfigured_runtime_withholds_registration() {
        // The capability flag admits wasm_compute into the permitted set, but
        // registration additionally requires a configured WASM runtime — with
        // none packaged, the tool is withheld rather than advertised.
        let caps = MobileToolCapabilities {
            allow_wasm_compute_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(!has(&reg, "wasm_compute"), "no WASM runtime is packaged");
        assert!(!has(&reg, "image_generate"));
        assert!(!has(&reg, "tunnel"));
        assert!(!has(&reg, "async_inbox"));
        assert!(!has(&reg, "sftp_workspace"));
    }

    #[test]
    fn image_generation_flag_alone_only_admits_image_generate() {
        let caps = MobileToolCapabilities {
            allow_image_generation_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "image_generate"));
        assert!(!has(&reg, "wasm_compute"));
        assert!(!has(&reg, "tunnel"));
        assert!(!has(&reg, "async_inbox"));
        assert!(!has(&reg, "sftp_workspace"));
    }

    #[test]
    fn tunnel_flag_alone_only_admits_tunnel() {
        let caps = MobileToolCapabilities {
            allow_tunnel_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "tunnel"));
        assert!(!has(&reg, "wasm_compute"));
        assert!(!has(&reg, "image_generate"));
        assert!(!has(&reg, "async_inbox"));
        assert!(!has(&reg, "sftp_workspace"));
    }

    #[test]
    fn async_inbox_flag_alone_only_admits_async_inbox() {
        let caps = MobileToolCapabilities {
            allow_async_inbox_mobile: true,
            ..MobileToolCapabilities::default()
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(has(&reg, "async_inbox"));
        assert!(!has(&reg, "wasm_compute"));
        assert!(!has(&reg, "image_generate"));
        assert!(!has(&reg, "tunnel"));
        assert!(!has(&reg, "sftp_workspace"));
    }

    #[test]
    fn sftp_workspace_and_tts_are_never_registered() {
        let caps = MobileToolCapabilities::default();
        let reg = ToolRegistry::build_for_allowed_mobile(&allowed_with_gated_names(), caps);
        assert!(!has(&reg, "sftp_workspace"));
        assert!(!has(&reg, "tts"));
        assert!(!has(&reg, "wasm_compute"));
        assert!(!has(&reg, "image_generate"));
        assert!(!has(&reg, "tunnel"));
        assert!(!has(&reg, "async_inbox"));
    }

    #[test]
    fn flags_cannot_resurrect_tools_absent_from_allowed_list() {
        let caps = MobileToolCapabilities {
            allow_ask_user_mobile: true,
            allow_plan_review_mobile: true,
            allow_subagents_mobile: true,
            allow_mcp_mobile: true,
            allow_wasm_compute_mobile: true,
            allow_image_generation_mobile: true,
            allow_tunnel_mobile: true,
            allow_async_inbox_mobile: true,
            fetched_resource_packs: Vec::new(),
        };
        let reg = ToolRegistry::build_for_allowed_mobile(&["read_file".to_string()], caps);
        assert!(!has(&reg, "spawn_subagent"));
        for always_on in ["ask_user", "exit_plan_mode", "mcp_call"] {
            assert!(has(&reg, always_on));
        }
    }

    #[test]
    fn non_gated_tools_still_follow_desktop_allow_list_rules() {
        let caps = MobileToolCapabilities::default();
        let reg = ToolRegistry::build_for_allowed_mobile(&["read_file".to_string()], caps);
        assert!(has(&reg, "read_file"));
        assert!(!has(&reg, "write_file"));
    }
}

#[cfg(test)]
mod resource_selector_tests {
    use super::*;

    #[test]
    fn spawn_subagent_only_requires_process_for_authenticated_cli_runtime() {
        let registry = ToolRegistry::build_default();
        let tool = registry
            .get("spawn_subagent")
            .expect("spawn_subagent must be registered");

        assert_eq!(tool.process_resource_kind_for(&serde_json::json!({})), None);
        assert_eq!(
            tool.process_resource_kind_for(&serde_json::json!({
                "runtime": {"kind": "rightkit_native", "modelId": "m"}
            })),
            None
        );
        assert_eq!(
            tool.process_resource_kind_for(&serde_json::json!({
                "runtime": {
                    "kind": "authenticated_cli",
                    "providerId": "codex",
                    "accountProfileId": "codex/default"
                }
            })),
            Some(rightkit_agent_engine_runtime_resources::ResourceKind::ChildProcess)
        );
    }

    // Needs the `host` feature: `lsp` is registered only under it.
    #[cfg(feature = "host")]
    #[test]
    fn default_registry_preserves_lsp_process_requirement() {
        let registry = ToolRegistry::build_default();
        let tool = registry.get("lsp").expect("lsp must be registered");

        assert_eq!(
            tool.process_resource_kind_for(&serde_json::json!({
                "operation": "diagnostics",
                "path": "src/lib.rs"
            })),
            Some(rightkit_agent_engine_runtime_resources::ResourceKind::Lsp)
        );
    }
}

#[cfg(test)]
mod scoped_registration_tests {
    use super::*;
    use crate::context::ToolContext;
    use crate::registry::ToolCatalogGenerationTracker;
    use crate::tool_trait::{Tool, ToolResult};
    use serde_json::{json, Value};

    struct ScopedFixtureTool {
        name: String,
        description: String,
    }

    impl ScopedFixtureTool {
        fn boxed(name: &str, description: &str) -> Box<dyn Tool> {
            Box::new(Self {
                name: name.to_string(),
                description: description.to_string(),
            })
        }
    }

    #[async_trait::async_trait]
    impl Tool for ScopedFixtureTool {
        fn name(&self) -> &str {
            &self.name
        }

        fn description(&self) -> &str {
            &self.description
        }

        fn input_schema(&self) -> Value {
            json!({"type": "object", "properties": {}})
        }

        async fn execute(&self, _args: Value, _ctx: &ToolContext) -> ToolResult {
            ToolResult::ok("scoped-fixture")
        }
    }

    /// Provider-visible schema projection, in the same shape the production
    /// provider client observes through `ToolCatalogGenerationTracker`.
    fn definitions(registry: &ToolRegistry) -> Vec<Value> {
        let mut defs = registry
            .all()
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name(),
                        "description": tool.description(),
                        "parameters": tool.input_schema(),
                    }
                })
            })
            .collect::<Vec<_>>();
        // Deterministic order so generation reflects membership, not iteration luck.
        defs.sort_by(|a, b| {
            a["function"]["name"]
                .as_str()
                .cmp(&b["function"]["name"].as_str())
        });
        defs
    }

    #[test]
    fn scope_unload_during_active_request_advances_only_future_generations() {
        let mut registry = ToolRegistry::new();
        let mut tracker = ToolCatalogGenerationTracker::default();
        let scope_a = RegistrationScopeId::new("mcp:scope-a");

        // register scope A
        registry
            .register_scoped(&scope_a, ScopedFixtureTool::boxed("alpha_one", "first"))
            .expect("register alpha_one");
        registry
            .register_scoped(&scope_a, ScopedFixtureTool::boxed("alpha_two", "second"))
            .expect("register alpha_two");
        assert_eq!(
            registry.scope_registrations(&scope_a),
            vec!["alpha_one".to_string(), "alpha_two".to_string()]
        );

        // provider request A snapshots generation N over an immutable schema set
        let request_a = tracker.observe(&definitions(&registry)).unwrap();
        let request_a_bytes = serde_json::to_vec(&definitions(&registry)).unwrap();
        let generation_n = request_a.generation;

        // unload scope A *while request A is in flight*
        let removed = registry.unload_scope(&scope_a);
        assert_eq!(removed, 2, "unload must remove every registration it owns");

        // request A is unaffected: its snapshot is by value, immutable.
        assert_eq!(request_a.generation, generation_n);
        assert_eq!(
            request_a_bytes,
            serde_json::to_vec(&vec![
                json!({"type":"function","function":{"name":"alpha_one","description":"first","parameters":{"type":"object","properties":{}}}}),
                json!({"type":"function","function":{"name":"alpha_two","description":"second","parameters":{"type":"object","properties":{}}}}),
            ])
            .unwrap(),
            "in-flight request bytes must stay byte-identical after unload"
        );

        // no stale tools survive the unload
        assert!(registry.get("alpha_one").is_none());
        assert!(registry.get("alpha_two").is_none());
        assert!(registry.scope_registrations(&scope_a).is_empty());
        assert!(registry.live_scopes().is_empty());

        // a future request sees a NEW generation
        let request_b = tracker.observe(&definitions(&registry)).unwrap();
        assert_eq!(
            request_b.generation,
            generation_n + 1,
            "unload must advance the catalog generation for future requests"
        );
        assert_ne!(request_a.digest_hex, request_b.digest_hex);
    }

    #[test]
    fn reconnect_produces_exactly_one_live_registration() {
        let mut registry = ToolRegistry::new();
        let scope = RegistrationScopeId::new("mcp:flaky-server");

        for attempt in 0..5 {
            // A reconnect re-registers the same names; it must not accumulate.
            registry
                .register_scoped(&scope, ScopedFixtureTool::boxed("svc_tool", "v"))
                .expect("re-register on reconnect");
            assert_eq!(
                registry
                    .all()
                    .iter()
                    .filter(|tool| tool.name() == "svc_tool")
                    .count(),
                1,
                "attempt {attempt} produced a duplicate registration"
            );
            assert_eq!(registry.scope_registrations(&scope), vec!["svc_tool"]);
        }

        // A disconnect removes it entirely.
        assert_eq!(registry.unload_scope(&scope), 1);
        assert!(registry.get("svc_tool").is_none());
        // Unloading twice is idempotent, not an error.
        assert_eq!(registry.unload_scope(&scope), 0);
    }

    #[test]
    fn scopes_cannot_steal_names_from_each_other_or_from_builtins() {
        let mut registry = ToolRegistry::new();
        let scope_a = RegistrationScopeId::new("ext:a");
        let scope_b = RegistrationScopeId::new("ext:b");

        registry
            .register_scoped(&scope_a, ScopedFixtureTool::boxed("shared_name", "a"))
            .expect("first owner registers");

        // Ownership is unambiguous: B cannot silently take A's name, because that
        // would break unload_scope(A)'s total-removal guarantee.
        let conflict = registry
            .register_scoped(&scope_b, ScopedFixtureTool::boxed("shared_name", "b"))
            .expect_err("second scope must be refused");
        assert_eq!(
            conflict,
            ScopedRegistrationError::OwnedByAnotherScope {
                tool: "shared_name".into(),
                owner: scope_a.clone(),
            }
        );

        // A built-in (unscoped) registration cannot be shadowed by a scope either.
        registry.register(ScopedFixtureTool::boxed("builtin_like", "builtin"));
        let shadow = registry
            .register_scoped(&scope_b, ScopedFixtureTool::boxed("builtin_like", "b"))
            .expect_err("shadowing a builtin must be refused");
        assert_eq!(
            shadow,
            ScopedRegistrationError::ShadowsBuiltin {
                tool: "builtin_like".into()
            }
        );

        // Unloading A leaves the builtin untouched.
        assert_eq!(registry.unload_scope(&scope_a), 1);
        assert!(registry.get("builtin_like").is_some());
    }

    // Needs the `host` feature: plugin loading (`build_default_with_plugins`)
    // exists only under it.
    #[cfg(feature = "host")]
    #[test]
    fn plugin_tools_are_scope_owned_and_fully_unloadable() {
        let dir = tempfile::TempDir::new().unwrap();
        let plugins_root = dir.path().join("plugins");
        for (id, tools) in [
            ("alpha", vec!["alpha_one", "alpha_two"]),
            ("beta", vec!["beta_one"]),
        ] {
            let plugin_dir = plugins_root.join(id);
            std::fs::create_dir_all(&plugin_dir).unwrap();
            std::fs::write(plugin_dir.join("plugin.py"), "").unwrap();
            std::fs::write(
                plugin_dir.join("plugin.json"),
                serde_json::json!({
                    "id": id,
                    "name": id,
                    "version": "1.0.0",
                    "description": "fixture plugin",
                    "entry": "plugin.py",
                    "provides_tools": tools,
                    "provides_commands": [],
                    "enabled": true
                })
                .to_string(),
            )
            .unwrap();
        }

        let mut registry = ToolRegistry::build_default_with_plugins(&plugins_root);
        // Ownership is attributable through the real registration path.
        assert_eq!(
            registry.owning_scope("alpha_one"),
            Some(&ToolRegistry::plugin_scope("alpha"))
        );
        assert_eq!(
            registry.scope_registrations(&ToolRegistry::plugin_scope("alpha")),
            vec!["alpha_one".to_string(), "alpha_two".to_string()]
        );
        assert!(registry.get("beta_one").is_some());

        // Unloading one plugin removes ALL of its tools and none of the other's.
        assert_eq!(registry.unload_plugin("alpha"), 2);
        assert!(registry.get("alpha_one").is_none());
        assert!(registry.get("alpha_two").is_none());
        assert!(
            registry.get("beta_one").is_some(),
            "unloading one plugin must not disturb another"
        );
        // Built-ins survive an unload.
        assert!(registry.get("read_file").is_some());
        // Idempotent.
        assert_eq!(registry.unload_plugin("alpha"), 0);

        // The session-disable entry point used by the daemon.
        assert_eq!(registry.unload_disabled_plugins(&["beta".to_string()]), 1);
        assert!(registry.get("beta_one").is_none());
    }
}
