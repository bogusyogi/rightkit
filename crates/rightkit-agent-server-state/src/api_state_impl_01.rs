use super::*;

impl DaemonState {
    pub fn new(token: impl Into<String>) -> Self {
        let team_store_path = default_team_store_path();
        let live_teams = load_team_store(&team_store_path);
        let message_store_path = default_message_store_path();
        let message_history = load_message_history_store(&message_store_path);
        let permission_rule_store_path = default_permission_rule_store_path();
        let permission_rule_store = load_permission_rule_store(&permission_rule_store_path);
        let permission_denial_store_path = default_permission_denial_store_path();
        let permission_denials = load_permission_denial_store(&permission_denial_store_path);
        let workspace_trust_store_path = default_workspace_trust_store_path();
        let workspace_trust_store = load_workspace_trust_store(&workspace_trust_store_path);
        let memory_backend: Arc<dyn rightkit_memory_client::backend::MemoryBackend> = Arc::new(
            rightkit_memory_client::backend::unavailable::UnavailableMemoryBackend::new(
                "backend_unavailable",
                rightkit_memory_client::membrane::OFF_REASON,
            ),
        );
        let instincts = crate::store_write::load_instincts(&default_instincts_store_path());
        let driver_host = match rightkit_agent_coding_tools::process_resource_authority::process_resource_governor() {
            Some(governor) => crate::driver_host_runtime::DriverHostRuntime::new().with_process_launch(
                Arc::new(
                    rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
                        rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter,
                        governor,
                        rightkit_agent_coding_tools::process_resource_authority::ResourceKind::ChildProcess,
                        true,
                    ),
                ),
            ),
            None => crate::driver_host_runtime::DriverHostRuntime::new(),
        };
        let cli_registry =
            Arc::new(rightkit_agents::driver_host::cli_runtime::CliAdapterRegistry::new());
        rightkit_agents::driver_host::cli_runtime::built_in::seed_registry(&cli_registry)
            .expect("built-in CLI registry must register atomically");
        let cli_registry_provider_ids = cli_registry.provider_ids().into_iter().collect();
        Self {
            context_degraded: None,
            external_observations: Arc::new(Mutex::new(
                crate::daemon::external_observations::ExternalObservationLoop::new(),
            )),
            fs_watch: Default::default(),
            memory_consolidation_status:
                rightkit_memory_client::consolidation_status::ConsolidationStatusState::new(),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            handoff_controller: Arc::new(rightkit_agent_coding_tools::handoff::HandoffController),
            mcp_pool: Arc::new(rightkit_mcp::agent_mcp::McpTransportPool::default()),
            driver_host,
            cli_registry,
            inference_scheduler: crate::inference_runtime::InferenceScheduler::new(
                crate::inference_runtime::default_active_stream_limit(),
            ),
            cli_executor: None,
            cli_bridge: None,
            qualification_bindings: Arc::new(std::sync::RwLock::new(HashSet::new())),
            cli_launch_contexts: None,
            driver_authority_lock: Arc::new(tokio::sync::Mutex::new(())),
            cli_registry_provider_ids,
            cli_delegation_policy: rightkit_agents::driver_host::cli_runtime::CliDelegationPolicy {
                allowed_child_providers: [
                    "claude",
                    "codex",
                    "grok",
                    "cursor",
                    "cline",
                    "commandcode",
                ]
                .into_iter()
                .map(rightkit_agents::driver_host::cli_runtime::CliProviderId::new)
                .collect(),
                default_child_provider: None,
                role_routes: std::collections::BTreeMap::new(),
                permit_model_provider_hints: true,
                max_depth: 2,
                max_parallel_children: 4,
                max_parallel_per_provider: std::collections::BTreeMap::new(),
            },
            cli_delegation_policies: Arc::new(Mutex::new(HashMap::new())),
            lineage_budgets: Arc::new(Mutex::new(HashMap::new())),
            deleted_session_ids: Arc::new(Mutex::new(HashSet::new())),
            token: token.into(),
            engine_cfg: None,
            engine_route_provider: None,
            licensed_features: Arc::new(Mutex::new(initial_license_features())),
            license_gate: None,
            license_enforced: crate::host_options::license_enforced(),
            agent_registry: Arc::new(AgentRegistry::with_builtins()),
            settings: Arc::new(Mutex::new(DaemonSettingsStore::default())),
            bound_port: 0,
            database_path: String::new(),
            learning: crate::learning::LearningHarness::new(),
            skillopt_runs: Arc::new(Mutex::new(
                rightkit_agent_learning::SkillOptimizationStore::new(),
            )),
            skillopt_store_path: None,
            memory_backend,
            membrane: Arc::new(rightkit_memory_client::membrane::Unavailable),
            transcript_exporter: None,
            mutation_diagnostics: None,
            instincts: Arc::new(Mutex::new(instincts)),
            audit: crate::audit::AuditLog::new(),
            observations: crate::observation::ObservationStore::new(),
            rollouts: crate::rollout_store::RolloutStore::new(),
            storage: None,
            storage_open_failure: None,
            cli_recovery_live_generations: Arc::new(
                crate::cli_recovery_runtime::LiveGenerationTable::new(),
            ),
            cli_recovery_live_epoch: Arc::new(
                crate::cli_recovery_runtime::LiveContextEpochState::default(),
            ),
            #[cfg(feature = "benchmarks")]
            comparisons: Arc::new(Mutex::new(HashMap::new())),
            trajectories: crate::trajectory::TrajectoryStore::new(),
            plugin_dir: default_plugin_dir(),
            provider_extensions: Arc::new(Mutex::new(
                rightkit_llm::agent_providers::ExtensionProviderRegistry::new(),
            )),
            plugin_marketplace_path: default_plugin_marketplace_path(),
            skill_dirs: default_skills_dirs(),
            mcp_user_config_path: default_mcp_user_config_path(),
            live_teams: Arc::new(Mutex::new(live_teams)),
            team_store_path,
            message_history: Arc::new(Mutex::new(message_history)),
            message_store_path,
            permission_rule_store: Arc::new(Mutex::new(permission_rule_store)),
            permission_rule_store_path,
            permission_denials: Arc::new(Mutex::new(permission_denials)),
            permission_denial_store_path,
            denial_tracker: Arc::new(Mutex::new(rightkit_agent_policy::DenialTracker::new())),
            workspace_trust_store: Arc::new(Mutex::new(workspace_trust_store)),
            workspace_trust_store_path,
            runtime_middleware: Arc::new(Mutex::new(
                rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry::default(),
            )),
            tool_invocation_cancellations: Arc::new(Mutex::new(Vec::new())),
            telegram_status: TelegramRemoteStatus {
                binding_store_path: crate::telegram_task::telegram_binding_store_path(),
                runtime: crate::telegram_task::new_telegram_runtime_status_store(),
                ..TelegramRemoteStatus::default()
            },
            specs: Arc::new(Mutex::new(rightkit_evidence::SpecStore::new())),
            spec_store_path: None,
            execution_backends: Arc::new(Mutex::new(default_execution_registry())),
            recipes: Arc::new(Mutex::new(RecipeStore::new())),
            recipe_store_path: None,
            presence: Arc::new(rightkit_daemon::loopback::Presence::new(
                rightkit_daemon::loopback::PresenceConfig::default(),
            )),
            workflows_feature: rightkit_workflow::control_plane::prelude::FeatureGate::v1_default(),
            workflow_api_state: None,
            shutdown_tx: Arc::new(tokio::sync::watch::channel(false).0),
            routing_cache: Arc::new(Mutex::new(HashMap::new())),
            session_plugin_activations: Arc::new(Mutex::new(
                rightkit_agent_plugins::SessionPluginActivations::new(),
            )),
            session_plugin_unloads: Arc::new(Mutex::new(HashMap::new())),
            mutation_journal_reports: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Attach the daemon's licence gate. From then on Pro features come only from the verified
    /// licence record, read live; the fixed set is ignored.
    pub fn with_license_gate(mut self, gate: Arc<crate::license::LicenseGate>) -> Self {
        self.license_gate = Some(gate);
        self
    }

    /// The pending blind comparisons of the benchmark routes; without the feature there are none.
    pub fn benchmark_comparisons(
        &self,
    ) -> Arc<Mutex<HashMap<String, rightkit_agent_orchestration::coding::BlindComparison>>> {
        #[cfg(feature = "benchmarks")]
        {
            self.comparisons.clone()
        }
        #[cfg(not(feature = "benchmarks"))]
        {
            Arc::default()
        }
    }

    pub fn license(&self) -> rightkit_agent_server_host::license_handle::License {
        rightkit_agent_server_host::license_handle::License::new(
            self.licensed_features.clone(),
            self.license_gate.clone(),
            self.license_enforced,
        )
    }

    pub fn fs_watch_ctx(&self) -> crate::api_fs_watch::FsWatchCtx {
        crate::api_fs_watch::FsWatchCtx {
            fs_watch: self.fs_watch.clone(),
        }
    }

    pub fn memory_ctx(&self) -> rightkit_agent_server_context::memory_ctx::MemoryCtx {
        rightkit_agent_server_context::memory_ctx::MemoryCtx {
            memory_backend: self.memory_backend.clone(),
            memory_consolidation_status: self.memory_consolidation_status.clone(),
        }
    }

    pub fn skillopt_ctx(&self) -> rightkit_agent_server_stores::skillopt_ctx::SkillOptCtx {
        rightkit_agent_server_stores::skillopt_ctx::SkillOptCtx {
            skillopt_runs: self.skillopt_runs.clone(),
            skillopt_store_path: self.skillopt_store_path.clone(),
            license: self.license(),
        }
    }

    pub fn skills_ctx(&self) -> rightkit_agent_server_stores::skills_ctx::SkillsCtx {
        rightkit_agent_server_stores::skills_ctx::SkillsCtx {
            skill_dirs: self.skill_dirs.clone(),
            trust: self.workspace_trust_records(),
        }
    }

    /// The Pro features in force right now.
    pub fn current_license_features(&self) -> HashSet<String> {
        self.license().current_license_features()
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        self.license().has_license_feature(feature)
    }

    pub fn dispatch_classifier(&self) -> Option<Arc<dyn DispatchClassifier>> {
        let cfg = self.engine_cfg.clone()?;
        // The dynamic client takes the checked path every turn uses (egress pin, native sign-in,
        // the Messages protocol on `api.anthropic.com`).
        let route = Arc::new(Mutex::new(crate::provider_client::projection_route(&cfg)));
        let llm: Arc<dyn rightkit_agent_engine_core::llm::LlmClient> =
            Arc::new(crate::provider_client::ProviderLlmClient::new_dynamic(
                route,
                Arc::new(rightkit_agent_coding_tools::ToolRegistry::new()),
            ));
        Some(Arc::new(LlmDispatchClassifier { llm }))
    }

    pub fn active_instinct_rules(&self) -> Vec<String> {
        lock_recover(&self.instincts, "instincts")
            .active()
            .iter()
            .map(|instinct| instinct.rule.clone())
            .collect()
    }

    pub fn with_telegram_remote_config(
        mut self,
        config: rightkit_agent_config::RemoteConfig,
    ) -> Self {
        let token_configured = config
            .telegram_token
            .as_deref()
            .map(str::trim)
            .is_some_and(|token| !token.is_empty());
        self.telegram_status = TelegramRemoteStatus {
            token_configured,
            allowed_user_count: config.telegram_allowed_users.len(),
            long_poll_requested: token_configured,
            binding_store_path: crate::telegram_task::telegram_binding_store_path(),
            runtime: self.telegram_status.runtime.clone(),
        };
        self
    }

    pub fn with_recipe_store_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let recipes = load_recipe_store(&path);
        self.recipe_store_path = Some(path);
        self.recipes = Arc::new(Mutex::new(recipes));
        self
    }

    pub fn with_skillopt_store_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let runs = crate::api_stores::load_skillopt_store(&path);
        self.skillopt_store_path = Some(path);
        self.skillopt_runs = Arc::new(Mutex::new(runs));
        self
    }

    pub fn with_spec_store_path(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let specs = crate::api_specs::load_spec_store(&path);
        self.spec_store_path = Some(path);
        self.specs = Arc::new(Mutex::new(specs));
        self
    }

    pub(crate) fn record_message_history(
        &self,
        message: rightkit_agent_coding_tools::MessageDispatch,
        delivery_status: &str,
        delivered_session_ids: Vec<String>,
        error: Option<String>,
    ) -> Result<(), String> {
        let row = MessageHistoryRow {
            id: format!("msg-{}", now_millis()),
            created_at: now_iso(),
            from_session_id: message.from_session_id,
            target_session_id: message.target_session_id,
            channel: message.channel,
            message: message.message,
            delivery_status: delivery_status.to_string(),
            delivered_session_ids,
            error,
        };
        // Several processes share this file: the row is appended to the list on disk under the
        // cross-process lock (never this process's list written whole), and the list as written
        // becomes the held one.
        match append_message_history_row(
            &self.message_store_path,
            &self.message_history,
            row.clone(),
        ) {
            Ok(()) => Ok(()),
            Err(error) => {
                // Not written: this process still lists the message, as before.
                let mut history = lock_recover(&self.message_history, "message_history");
                history.push(row);
                if history.len() > 500 {
                    let keep_from = history.len().saturating_sub(500);
                    history.drain(0..keep_from);
                }
                Err(error)
            }
        }
    }

    pub(crate) fn seed_persistent_permission_rules(
        &self,
        rules: &mut rightkit_agent_policy::RuleStore,
        workspace_root: &str,
        keep_allows: bool,
    ) {
        // Another process of the host may have added a rule (a deny) since this one read the file:
        // a session started now gets the rules as they are on disk. One `stat` when unchanged.
        crate::api_stores::refresh_permission_rule_store(
            &self.permission_rule_store_path,
            &self.permission_rule_store,
        );
        let store = lock_recover(&self.permission_rule_store, "permission_rule_store").clone();
        // Matched by normalised workspace key (trailing separators, case, links), not raw text.
        let project_rules = crate::api_skills::project_rules_for(&store, workspace_root);
        for (source, persisted) in [
            (rightkit_agent_policy::RuleSource::User, &store.user),
            (rightkit_agent_policy::RuleSource::Project, &project_rules),
        ] {
            let parsed: Option<Vec<rightkit_agent_policy::Rule>> = persisted
                .iter()
                .map(|rule| {
                    parse_permission_decision(&rule.effect).map(|effect| {
                        rightkit_agent_policy::Rule::new(rule.pattern.clone(), effect, source)
                    })
                })
                .collect();
            let installed = match parsed {
                Some(mut batch) => {
                    batch.retain(|rule| {
                        keep_allows
                            || rule.effect != rightkit_agent_policy::PermissionDecision::Allow
                    });
                    rules.try_add_all(batch).map_err(|e| e.to_string())
                }
                None => Err("invalid permission rule effect".to_string()),
            };
            if let Err(error) = installed {
                // Never install a set containing a malformed rule, and never let
                // it authorize anything: keep only the well-formed deny/ask
                // rules so a bad entry cannot drop a valid deny.
                tracing::warn!(%error, ?source, "persisted permission rules invalid; keeping valid deny/ask rules only");
                for rule in persisted {
                    if let Some(effect) = parse_permission_decision(&rule.effect) {
                        let rule =
                            rightkit_agent_policy::Rule::new(rule.pattern.clone(), effect, source);
                        if effect != rightkit_agent_policy::PermissionDecision::Allow
                            && rule.validate().is_ok()
                        {
                            rules.add(rule);
                        }
                    }
                }
            }
        }
    }

    pub fn workspace_trust_for(
        &self,
        workspace_root: &str,
    ) -> rightkit_agent_policy::WorkspaceTrust {
        self.workspace_trust_record(workspace_root)
            .and_then(|record| parse_workspace_trust_label(&record.trust))
            .unwrap_or(rightkit_agent_policy::WorkspaceTrust::Untrusted)
    }

    /// `WorkspaceTrustRecords::record` over this daemon's records.
    pub fn workspace_trust_record(
        &self,
        workspace_root: &str,
    ) -> Option<crate::api_stores::WorkspaceTrustRecord> {
        self.workspace_trust_records().record(workspace_root)
    }

    fn workspace_trust_records(
        &self,
    ) -> rightkit_agent_server_stores::skills_ctx::WorkspaceTrustRecords {
        rightkit_agent_server_stores::skills_ctx::WorkspaceTrustRecords::new(
            self.workspace_trust_store.clone(),
            self.workspace_trust_store_path.clone(),
        )
    }
}

/// Binding operations for the active CLI executor. Daemon state owns the backing map.
pub struct StoredCliLaunchContexts {
    pub(super) storage: crate::api::SharedStorage,
    pub(super) contexts: std::sync::RwLock<HashMap<String, ScopedCliLaunchContext>>,
}

#[derive(Clone)]
pub(super) struct ScopedCliLaunchContext {
    pub(super) session_id: String,
    pub(super) agent_id: String,
    pub(super) context: rightkit_agents::driver_host::cli_runtime::CliExecutorLaunchContext,
}

impl DaemonState {
    /// The current executor's binding store, absent when this daemon has no CLI executor.
    pub fn cli_launch_contexts(&self) -> Option<&StoredCliLaunchContexts> {
        self.cli_launch_contexts.as_deref()
    }
}

impl StoredCliLaunchContexts {
    pub(super) fn new(storage: crate::api::SharedStorage) -> Self {
        Self {
            storage,
            contexts: std::sync::RwLock::new(HashMap::new()),
        }
    }

    pub fn insert(
        &self,
        binding_id: String,
        session_id: String,
        agent_id: String,
        context: rightkit_agents::driver_host::cli_runtime::CliExecutorLaunchContext,
    ) -> Result<(), rightkit_agents::driver_host::cli_runtime::AgentRuntimeError> {
        self.contexts
            .write()
            .map_err(|_| {
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "launch_context_lock",
                    "launch context map is poisoned",
                )
            })?
            .insert(
                binding_id,
                ScopedCliLaunchContext {
                    session_id,
                    agent_id,
                    context,
                },
            );
        Ok(())
    }

    pub fn remove(&self, binding_id: &str) {
        if let Ok(mut contexts) = self.contexts.write() {
            contexts.remove(binding_id);
        }
    }
}

impl rightkit_agents::driver_host::cli_runtime::CliExecutorLaunchContextProvider
    for StoredCliLaunchContexts
{
    fn resolve(
        &self,
        provider_id: &rightkit_agents::driver_host::cli_runtime::CliProviderId,
        profile_id: &rightkit_agents::driver_host::cli_runtime::CliAccountProfileId,
        session_id: &str,
        agent_id: &str,
        binding_id: &str,
    ) -> Result<
        rightkit_agents::driver_host::cli_runtime::CliExecutorLaunchContext,
        rightkit_agents::driver_host::cli_runtime::AgentRuntimeError,
    > {
        let scoped = self
            .contexts
            .read()
            .map_err(|_| {
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "launch_context_lock",
                    "launch context map is poisoned",
                )
            })?
            .get(binding_id)
            .cloned()
            .ok_or_else(|| {
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "launch_context_missing",
                    "binding has no scoped launch context",
                )
            })?;
        if scoped.session_id != session_id || scoped.agent_id != agent_id {
            return Err(
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "launch_context_identity_mismatch",
                    "launch context does not belong to requested session and agent",
                ),
            );
        }
        if provider_id.as_str() == "claude" {
            // Claude keeps no stored profile row: its sign-in is the person's own Claude Code
            // folder, picked per chat, and the engine built this context from that account when
            // it opened the runtime (`apply_claude_account`). Two chats can run on two folders
            // under the one profile id, so there is no single stored home to compare with.
            let profile = &scoped.context.profile;
            if profile.id.as_str() != profile_id.as_str()
                || profile.provider_id.as_str() != provider_id.as_str()
                || !profile.signed_in
                || profile.auth_mode
                    != rightkit_agents::driver_host::cli_runtime::CliAuthMode::NativeCliAccount
                || !profile.managed_home.is_dir()
            {
                return Err(
                    rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                        "profile_not_eligible",
                        "the chat's Claude account holds no sign-in",
                    ),
                );
            }
            return Ok(scoped.context);
        }
        let store = self.storage.try_lock().map_err(|_| {
            rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                "profile_store_busy",
                "profile storage is busy",
            )
        })?;
        let row = store
            .get_cli_account_profile(profile_id.as_str())
            .map_err(|error| {
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "profile_store",
                    error.to_string(),
                )
            })?
            .ok_or_else(|| {
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "profile_not_found",
                    "authenticated CLI profile is not persisted",
                )
            })?;
        if row.provider_id != provider_id.as_str()
            || row.auth_mode != "native_cli_account"
            || !row.signed_in
        {
            return Err(
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "profile_not_eligible",
                    "profile is not a signed-in native CLI account",
                ),
            );
        }
        if scoped.context.profile.id.as_str() != profile_id.as_str()
            || scoped.context.profile.provider_id.as_str() != provider_id.as_str()
            || scoped.context.profile.managed_home.as_os_str()
                != std::ffi::OsStr::new(&row.managed_home)
        {
            return Err(
                rightkit_agents::driver_host::cli_runtime::AgentRuntimeError::new(
                    "launch_context_profile_mismatch",
                    "scoped launch profile no longer matches persisted profile",
                ),
            );
        }
        Ok(scoped.context)
    }
}

/// The default execution registry. rightkit-sandbox's local backend names its workspace root
/// `<default state folder>/workspaces/{workspaceId}`; the host's on-disk execution workspaces live
/// under its own state folder, so the root is set here to that folder's name.
pub(super) fn default_execution_registry() -> rightkit_sandbox::execution::ExecutionBackendRegistry
{
    let mut registry = rightkit_sandbox::execution::ExecutionBackendRegistry::default();
    for backend in &mut registry.backends {
        if backend.id == "local" {
            backend.workspace_layout.root = format!(
                "{}/workspaces/{{workspaceId}}",
                rightkit_agent_config::state_dir_name()
            );
        }
    }
    registry
}
