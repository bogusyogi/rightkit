use super::*;
pub use rightkit_agent_server_live::live_session::{
    CacheWarmth, CompletionEvidence, DriverToolRequest, LiveSession, PendingElicitation,
    PendingElicitationCleanup, RouteOverrides, SessionIdentity, SessionSeed,
    SESSION_MSG_CHANNEL_CAPACITY,
};
pub use rightkit_agent_server_log::{lock_recover, SharedStorage};

// ── ask_user questioner ─────────────────────────────────────────────────────

pub(super) static QUESTION_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Bridges the `ask_user` tool to the operator: emits `UserQuestionAsked` on the
/// session conduit, then blocks on a oneshot until the answer route resolves it.
pub(super) struct DaemonQuestioner {
    pub(super) session_id: String,
    pub(super) conduit: Arc<Conduit>,
    pub(super) store: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<serde_json::Value>>>>,
    pub(super) sandbox_grant_prompts: Arc<std::sync::atomic::AtomicBool>,
}

impl rightkit_agent_coding_tools::UserQuestioner for DaemonQuestioner {
    fn supports_sandbox_grants(&self) -> bool {
        self.sandbox_grant_prompts
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn ask(
        &self,
        questions: serde_json::Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<serde_json::Value, String>> + Send>,
    > {
        let session_id = self.session_id.clone();
        let conduit = self.conduit.clone();
        let store = self.store.clone();
        Box::pin(async move {
            let parsed: Vec<rightkit_agent_engine_protocol::UserQuestion> =
                serde_json::from_value(questions).map_err(|e| format!("invalid questions: {e}"))?;
            let qid = format!(
                "q-{}-{}",
                now_millis(),
                QUESTION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let (tx, rx) = tokio::sync::oneshot::channel::<serde_json::Value>();
            lock_recover(&store, "session.pending_questions").insert(qid.clone(), tx);
            crate::api_sessions::approvals::note_pending_question(&session_id, &qid, &parsed);

            let seq = conduit.next_seq();
            conduit.publish(ProtocolEvent::UserQuestionAsked {
                session_id: session_id.clone(),
                seq,
                created_at: now_iso(),
                question_id: qid.clone(),
                questions: parsed,
            });

            // Human interaction is live, but never unbounded: a disconnected
            // client must release the pending request instead of pinning a
            // worker forever. The keyed answer route remains the sole way to
            // resolve a question before this deadline.
            let waited = tokio::time::timeout(std::time::Duration::from_secs(30 * 60), rx).await;
            crate::api_sessions::approvals::forget_pending_question(&session_id, &qid);
            let answer = match waited {
                Ok(result) => result.map_err(|_| "question was cancelled".to_string())?,
                Err(_) => {
                    lock_recover(&store, "session.pending_questions").remove(&qid);
                    return Err("question timed out awaiting operator response".to_string());
                }
            };

            let seq2 = conduit.next_seq();
            conduit.publish(ProtocolEvent::UserQuestionAnswered {
                session_id,
                seq: seq2,
                created_at: now_iso(),
                question_id: qid,
            });
            Ok(answer)
        })
    }
}

// ── Daemon state ──────────────────────────────────────────────────────────────

/// Per-session plugin unload bookkeeping: plugin ids and the unload count.
pub(crate) type SessionPluginUnloadMap = std::collections::HashMap<String, (Vec<String>, usize)>;

#[derive(Clone)]
pub struct DaemonState {
    /// Set when Membrane context was unavailable and turns run visibly degraded.
    pub context_degraded: Option<String>,
    /// PL-009 durable observation loop shared by daemon callers.
    pub external_observations:
        Arc<Mutex<crate::daemon::external_observations::ExternalObservationLoop>>,
    /// VG-003: daemon-wide `fs/watch` manager. One debounced `FileWatcher`
    /// core backs every client's watches, matching the donor's
    /// one-watcher-per-process shape.
    pub fs_watch: crate::api_fs_watch::FsWatchManager,
    /// FM-074/FM-091 dream-cycle status projection (A11): last consolidation
    /// run's outcome, surfaced via `GET /memory/consolidation-status`.
    pub memory_consolidation_status:
        rightkit_memory_client::consolidation_status::ConsolidationStatusState,
    pub sessions: Arc<Mutex<HashMap<String, Arc<LiveSession>>>>,
    /// Shared authority for root-controller handoffs. Intake paths consult
    /// this controller before accepting work for a session being transferred.
    pub handoff_controller: Arc<rightkit_agent_coding_tools::handoff::HandoffController>,
    /// Daemon-lifetime canonical MCP transport pool (master-change 3.4).
    /// Sessions loading the same server share one transport (one process +
    /// N leases) instead of spawning per-session copies.
    pub mcp_pool: Arc<rightkit_mcp::agent_mcp::McpTransportPool>,
    /// Vendor reasoning-process supervisor. Execution authority remains in
    /// the live session gateway; this owns only process lifecycle and wire I/O.
    pub(crate) driver_host: crate::driver_host_runtime::DriverHostRuntime,
    /// Live adapter/transport registry. This is retained alongside the executor
    /// so discovery, login status, attestation, & runtime dispatch consult one
    /// source of truth rather than a copied provider list.
    pub cli_registry: Arc<rightkit_agents::driver_host::cli_runtime::CliAdapterRegistry>,
    /// Shared generic-inference admission gate. Vendor CLI transports remain
    /// outside this gate until post-parity cleanup; Direct/Omni callers use it.
    pub(crate) inference_scheduler: crate::inference_runtime::InferenceScheduler,
    /// Authenticated-CLI child agent executor. PR 5: when a
    /// `SubagentSpawner::spawn` call arrives with
    /// `SubagentSpawnOptions::runtime = Some(AuthenticatedCli { ... })`,
    /// the spawn helper drives this executor instead of the legacy
    /// native path. `None` while the daemon is still booting or in
    /// tests that do not wire the bridge.
    pub cli_executor:
        Option<Arc<rightkit_agents::driver_host::cli_runtime::AuthenticatedCliExecutor>>,
    pub(crate) cli_bridge: Option<Arc<crate::driver_host_runtime::DaemonCliDriverBridge>>,
    pub(crate) qualification_bindings: Arc<std::sync::RwLock<HashSet<String>>>,
    /// Binding-scoped plaintext launch material. Secrets live only in memory;
    /// storage retains lease hashes and non-secret binding metadata.
    pub(crate) cli_launch_contexts: Option<Arc<crate::api::api_state::StoredCliLaunchContexts>>,
    /// Serializes binding + lease + process authority transitions. This closes
    /// start/open/resume races where a losing request could invalidate a live
    /// process instance or rotate its lease underneath it.
    pub(crate) driver_authority_lock: Arc<tokio::sync::Mutex<()>>,
    /// Snapshot of the provider ids the `CliAdapterRegistry` knows
    /// about. Re-read on every spawn so adapters registered after the
    /// daemon came up (hot reload, PR 3 attestation updates) take
    /// effect without a restart.
    pub cli_registry_provider_ids:
        std::collections::BTreeSet<rightkit_agents::driver_host::cli_runtime::CliProviderId>,
    /// Session-scoped delegation policy that decides whether a
    /// requested CLI runtime is honoured. Stored on the daemon
    /// rather than the session because PR 5 ships a single global
    /// default; per-session overrides land in PR 12 (desktop UI).
    pub cli_delegation_policy: rightkit_agents::driver_host::cli_runtime::CliDelegationPolicy,
    pub cli_delegation_policies:
        Arc<Mutex<HashMap<String, rightkit_agents::driver_host::cli_runtime::CliDelegationPolicy>>>,
    /// Root-session id to live shared budget ledger. Weak entries prevent this
    /// runtime index from retaining dormant lineages; resume reconstructs spent
    /// state from persisted usage events when no live member remains.
    pub lineage_budgets:
        Arc<Mutex<HashMap<String, std::sync::Weak<rightkit_agent_engine_core::LineageBudget>>>>,
    /// Session ids explicitly deleted by the operator. Event/session persisters
    /// consult this set while holding the same mutex through their storage write,
    /// preventing an interrupted background agent from resurrecting deleted rows.
    pub deleted_session_ids: Arc<Mutex<HashSet<String>>>,
    pub token: String,
    pub engine_cfg: Option<EngineConfig>,
    /// The provider route the daemon's own engine was started on (`--provider`, or the
    /// `provider::model` form of `--model`), when one was named. A session created without a
    /// route runs on `engine_cfg`; its children need this name to stay on the same route instead
    /// of re-deriving a provider from the model's name.
    pub engine_route_provider: Option<String>,
    /// Fixed Pro feature set. Empty in production, where the licence gate below decides; only a
    /// test or `test-mode` build seeds it (never from the environment).
    pub licensed_features: Arc<Mutex<HashSet<String>>>,
    /// The daemon's own verification of the stored licence record (`crate::license`). When set it
    /// is the only source of Pro features; absent means no licence locators were given (Free).
    pub license_gate: Option<Arc<crate::license::LicenseGate>>,
    /// Whether a missing Pro feature refuses a route (the host option `license_enforced`). When it
    /// is false every feature check passes for every user: Pro exists but nothing is enforced.
    pub license_enforced: bool,
    pub agent_registry: Arc<AgentRegistry>,
    pub settings: Arc<Mutex<DaemonSettingsStore>>,
    /// The actual TCP port the daemon bound to (0 until `with_runtime_info`).
    pub bound_port: u16,
    /// Absolute path to the SQLite database backing this daemon.
    pub database_path: String,
    /// Self-evaluating harness: per-role performance + learning proposals.
    pub learning: crate::learning::LearningHarness,
    /// Approved taste/memory instincts injected into session system prompts.
    pub instincts: Arc<Mutex<rightkit_agent_learning::InstinctStore>>,
    /// Named SkillOpt-style optimization runs and candidate skill bundles.
    pub skillopt_runs: Arc<Mutex<rightkit_agent_learning::SkillOptimizationStore>>,
    /// Durable SkillOpt run ledger path.
    pub skillopt_store_path: Option<PathBuf>,
    /// One sticky, startup-selected memory authority shared by routes, tools,
    /// session retrieval, & compaction.
    pub memory_backend: Arc<dyn rightkit_memory_client::backend::MemoryBackend>,
    /// Pulse Membrane CLI adapter (`{app}-membrane-cli`); `Unavailable` when Pulse is not
    /// installed. Every call is bounded by the adapter timeout.
    pub membrane: Arc<dyn rightkit_memory_client::membrane::MembraneBackend + Send + Sync>,
    /// Lane-C native session-transcript exporter on the same authenticated
    /// binding. `None` when the installation identity recorded no usable
    /// service claim at bind time — durable events simply remain RightKit-
    /// local rather than reaching any fallback transport.
    pub transcript_exporter:
        Option<Arc<crate::native_transcript_exporter::NativeTranscriptExporter>>,
    /// Optional only while Hub Diagnostics binding is unavailable; engine
    /// fails closed at its pre-effect mutation seam when this is absent.
    pub mutation_diagnostics: Option<Arc<dyn rightkit_agent_engine_core::MutationDiagnostics>>,
    /// Write-once, hash-chained governance audit log.
    pub audit: crate::audit::AuditLog,
    /// Observation layer: per-agent execution records feeding TasteScore.
    pub observations: crate::observation::ObservationStore,
    /// Active staged model rollouts (change governance).
    pub rollouts: crate::rollout_store::RolloutStore,
    /// Session/event store, when persistence is available. Used to purge a
    /// session's persisted rows on delete.
    pub storage: Option<SharedStorage>,
    /// Why the daemon's database could not be opened at start, when it could not (rule 7). While set,
    /// the daemon refuses to start a turn rather than run without persistence.
    pub storage_open_failure: Option<String>,
    /// Live process-generation table for the CLI runtime recovery flow
    /// (PR 13). One entry per binding; advanced when the supervisor
    /// restarts a vendor process.
    pub cli_recovery_live_generations: Arc<crate::cli_recovery_runtime::LiveGenerationTable>,
    /// Live RightKit context epoch for the CLI runtime recovery flow
    /// (PR 13). Bumped when workspace trust changes, the user
    /// re-authenticates, the model changes, or the policy changes.
    pub cli_recovery_live_epoch: Arc<crate::cli_recovery_runtime::LiveContextEpochState>,
    /// Pending blind model comparisons, keyed by comparison id.
    #[cfg(feature = "benchmarks")]
    pub comparisons:
        Arc<Mutex<HashMap<String, rightkit_agent_orchestration::coding::BlindComparison>>>,
    /// Captured high-quality run trajectories for fine-tuning export.
    pub trajectories: crate::trajectory::TrajectoryStore,
    /// Directory containing installed plugin folders with `plugin.json` manifests.
    pub plugin_dir: PathBuf,
    /// Live provider-extension registry owned by daemon state. Extensions
    /// remain provenance-bearing and untrusted until host policy grants trust.
    pub provider_extensions: Arc<Mutex<rightkit_llm::agent_providers::ExtensionProviderRegistry>>,
    /// File-backed marketplace catalog used for plugin discovery/install.
    pub plugin_marketplace_path: PathBuf,
    /// Local skill directories scanned by `/skills` and aligned with `invoke_skill`.
    pub skill_dirs: Vec<PathBuf>,
    /// User-level MCP config path managed by `/mcp` routes.
    pub mcp_user_config_path: PathBuf,
    /// Live team definitions created by agent/team tools.
    pub live_teams: Arc<Mutex<HashMap<String, rightkit_agent_coding_tools::TeamDefinition>>>,
    /// Durable user-level team-definition index.
    pub team_store_path: PathBuf,
    /// Durable inter-session message ledger.
    pub message_history: Arc<Mutex<Vec<MessageHistoryRow>>>,
    pub message_store_path: PathBuf,
    /// Durable user/project permission rules inherited by new live sessions.
    pub permission_rule_store: Arc<Mutex<PersistentPermissionRuleStore>>,
    pub permission_rule_store_path: PathBuf,
    /// Durable recent permission-denial ledger.
    pub permission_denials: Arc<Mutex<Vec<PermissionDenialRow>>>,
    pub permission_denial_store_path: PathBuf,
    /// In-memory denial ledger (FM-030) — every `PermissionVerdict::Deny`
    /// records tool/reason/session/timestamp synchronously. Queried via
    /// `GET /diagnostics/denials` and included redacted in support bundles.
    pub denial_tracker: Arc<Mutex<rightkit_agent_policy::DenialTracker>>,
    /// Durable per-project trust choices used by new session policy.
    pub workspace_trust_store: Arc<Mutex<WorkspaceTrustStore>>,
    pub workspace_trust_store_path: PathBuf,
    /// Operator-visible runtime middleware registry and local span store.
    pub runtime_middleware:
        Arc<Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>>,
    /// Operator-requested cancellation facts for tool invocations. This remains
    /// separate from approval resolution so cancellation is immediately auditable.
    pub tool_invocation_cancellations:
        Arc<Mutex<Vec<crate::api_tool_invocations::ToolInvocationCancellation>>>,
    /// Secret-redacted remote/Telegram startup configuration for status UI.
    pub telegram_status: TelegramRemoteStatus,
    /// Explicit spec-mode artifact store. Normal sessions do not consult it
    /// unless the operator chooses to create or bind a spec.
    pub specs: Arc<Mutex<rightkit_evidence::SpecStore>>,
    /// Durable file backing specs, tasks, and spec analysis runs when configured.
    pub spec_store_path: Option<PathBuf>,
    /// Named execution backend registry. Tool routing still uses the existing
    /// local execution path until backend-aware execution is enabled.
    pub execution_backends: Arc<Mutex<rightkit_sandbox::execution::ExecutionBackendRegistry>>,
    /// Installed recipes and local run records.
    pub recipes: Arc<Mutex<RecipeStore>>,
    /// Durable file backing recipes and local run records when configured.
    pub recipe_store_path: Option<PathBuf>,
    /// Client-presence lifecycle (U-F): attached app/CLI leases, the 409 rule and the exit rule,
    /// owned by `rightkit_daemon::loopback::Presence`. A daemon no client ever attached to (bare
    /// dev/test) never self-exits.
    pub presence: Arc<rightkit_daemon::loopback::Presence>,
    /// Resolved workflow feature gate (ADR-0021 / WP-09). Mirrors
    /// `HostConfig.features.workflows_enabled`. The router mount in
    /// [`api_router::build_router`] consults this to decide whether to merge
    /// the workflow surface into the daemon's main router.
    pub workflows_feature: rightkit_workflow::control_plane::prelude::FeatureGate,
    /// Per-router state for the workflow control plane REST surface. Built
    /// only when storage is available; `None` lets the daemon serve without
    /// the workflow surface even if the feature flag is on (e.g. a dev
    /// daemon with an in-memory storage that's deliberately disabled).
    pub workflow_api_state: Option<Arc<crate::api_workflows::WorkflowApiState>>,
    /// Per-process routing decision cache (R1a-L3 SPEC 4). Keyed by
    /// `(conductor_run_id, role)`; sibling workers spawned from the same
    /// conductor read the cached routed model verbatim so they share the
    /// prefix-cache slot the first spawn established.
    pub routing_cache: crate::router_seam::RoutingCache,
    /// Per-session plugin activation overrides (FM-156). Global enable/disable
    /// is persisted in `plugin.json`; per-session overrides let a session
    /// enable a globally-disabled plugin or disable a globally-enabled one
    /// without touching the manifest. Stored in-memory per daemon lifetime;
    /// clearing on session delete prevents leak.
    pub session_plugin_activations: Arc<Mutex<rightkit_agent_plugins::SessionPluginActivations>>,
    /// EXT-001: which plugin scopes were unloaded from a session's tool
    /// registry because they are disabled for that session, and how many
    /// registrations that removed.
    ///
    /// Observable so the unload is provable at the call site rather than only
    /// logged: a test that merely composes the same calls would pass with the
    /// production wiring deleted.
    pub session_plugin_unloads: Arc<Mutex<SessionPluginUnloadMap>>,
    /// EFF-006: reconciliation of mutation batches that never settled,
    /// recorded per session when that session opened its workspace.
    ///
    /// Observable so the reconciliation is provable rather than only logged:
    /// a `prepared` journal is not evidence that nothing ran, and a test must
    /// be able to assert the sweep actually happened at session creation.
    pub mutation_journal_reports: Arc<
        Mutex<
            std::collections::HashMap<
                String,
                Vec<rightkit_agent_coding_tools::file_service::JournalReconciliation>,
            >,
        >,
    >,
    /// Live executed-task evaluator. Production uses the daemon's real
    /// conductor/sub-agent seams; tests may replace it with a deterministic
    /// executor to exercise the authenticated HTTP contract without spending
    /// provider credits.
    #[cfg(feature = "benchmarks")]
    pub(crate) executed_bakeoff_runtime: Arc<dyn crate::api_benchmarks::ExecutedBakeoffRuntime>,
    /// Broadcast one-shot: closed/sent when the client-presence reaper decides
    /// the daemon should shut down. `main_runtime_server::serve` races this
    /// against Ctrl-C/SIGTERM inside `axum::serve(...).with_graceful_shutdown`.
    pub shutdown_tx: Arc<tokio::sync::watch::Sender<bool>>,
}

// Sub-state extraction for the extracted `{app}-attention` crate (crate-
// extraction pilot, docs/pending/rust-build-surgery.md). The attention domain
// never reads any `DaemonState` field, so its sub-state is empty; this impl
// lets axum mount `rightkit_agent_engine_attention::attention_routes()` — a
// `Router<rightkit_agent_engine_attention::AttentionRouterState>` — directly into the
// `Router<DaemonState>` built in `api_router.rs` via `.merge()`, without the
// attention crate ever naming `DaemonState`.
impl axum::extract::FromRef<DaemonState> for rightkit_agent_engine_attention::AttentionRouterState {
    fn from_ref(_state: &DaemonState) -> Self {
        rightkit_agent_engine_attention::AttentionRouterState
    }
}
