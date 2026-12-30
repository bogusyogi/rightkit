// Refactor-1 KRN session-execution host seam.
//
// This sits below CLI/TUI presentation. `EngineTurnHost` remains a terminal
// adapter; ordinary turns converge here through `main_runtime::run_session`.
// InlineHost reuses the same in-process `DaemonState`/`LiveSession` runtime
// without binding HTTP. ServiceHost is the existing daemon transport.

use super::*;

/// R15 (headless-cli.md section 2.5): how long an interrupt may wait for the
/// turn to settle before the outcome is reported as unknown (exit 3).
pub(in super::super) const RUN_INTERRUPT_SETTLE_WAIT: std::time::Duration =
    std::time::Duration::from_secs(10);

/// Error text of `wait_for_quiescence` when a turn is still running after ten seconds.
pub(in super::super) const TURN_SETTLE_TIMEOUT_MESSAGE: &str =
    "engine turn did not settle within ten seconds";

/// The environment variable that names the run host (`{prefix}_RUN_HOST`), computed at use.
pub(in super::super) fn run_host_env() -> String {
    rightkit_agent_config::env_name("RUN_HOST")
}

/// Per-presentation-turn cancellation. Completion is published only before
/// admission or after the engine has settled; dropping a feed is not completion.
pub(in super::super) struct RunCancellation {
    pub(in super::super) host: OnceLock<(SessionExecutionHost, String)>,
    pub(in super::super) requested: tokio_util::sync::CancellationToken,
    pub(in super::super) admission_started: std::sync::atomic::AtomicBool,
    pub(in super::super) completion: tokio::sync::watch::Sender<Option<Result<(), String>>>,
    /// Live projection events (token/tool-output deltas) observed on this
    /// turn's live conduit stream, drained by the interactive presentation.
    /// The durable journal does not store them (EVT-002).
    pub(in super::super) live_projections: Mutex<VecDeque<serde_json::Value>>,
}

impl RunCancellation {
    pub(in super::super) fn new() -> Arc<Self> {
        let (completion, _) = tokio::sync::watch::channel(None);
        Arc::new(Self {
            host: OnceLock::new(),
            requested: tokio_util::sync::CancellationToken::new(),
            admission_started: std::sync::atomic::AtomicBool::new(false),
            completion,
            live_projections: Mutex::new(VecDeque::new()),
        })
    }

    /// Bound on undrained live projections; the oldest are dropped first
    /// (a projection may be dropped without changing settled truth).
    pub(in super::super) const LIVE_PROJECTION_CAP: usize = 4096;

    pub(in super::super) fn push_live_projection(&self, event: &serde_json::Value) {
        if !matches!(
            event.get("$kind").and_then(serde_json::Value::as_str),
            Some("assistantDelta" | "toolOutputDelta" | "toolArgumentsPartial")
        ) {
            return;
        }
        let mut queue = self
            .live_projections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queue.len() >= Self::LIVE_PROJECTION_CAP {
            queue.pop_front();
        }
        queue.push_back(event.clone());
    }

    pub(in super::super) fn drain_live_projections(&self) -> Vec<serde_json::Value> {
        self.live_projections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect()
    }

    pub(in super::super) async fn cancel_and_wait(&self) -> Result<(), String> {
        self.requested.cancel();
        let mut completion = self.completion.subscribe();
        tokio::time::timeout(RUN_INTERRUPT_SETTLE_WAIT, async {
            loop {
                if let Some(result) = completion.borrow_and_update().clone() {
                    return result;
                }
                completion
                    .changed()
                    .await
                    .map_err(|_| "turn completion channel closed".to_string())?;
            }
        })
        .await
        .map_err(|_| {
            "Turn cancellation is still awaiting engine settlement; replacement was not started."
                .to_string()
        })?
    }

    pub(in super::super) fn settled(&self) {
        self.completion.send_replace(Some(Ok(())));
    }

    /// Await until cancellation is requested. Used for cancellable
    /// pre-admission waits (e.g. context readiness) that run before any
    /// engine turn is actually admitted, so a cancel arriving during that
    /// wait resolves promptly instead of only being observable afterward.
    pub(in super::super) async fn cancelled(&self) {
        self.requested.cancelled().await
    }

    pub(in super::super) fn require_settled(&self) -> Result<(), String> {
        self.completion.borrow().clone().unwrap_or_else(|| {
            Err("Previous engine turn has not settled; new turn was not started.".to_string())
        })
    }

    pub(in super::super) fn finish(&self) {
        if self.completion.borrow().is_none() {
            let result = if self
                .admission_started
                .load(std::sync::atomic::Ordering::Acquire)
            {
                Err("Turn feed ended without confirmed engine settlement.".to_string())
            } else {
                Ok(())
            };
            self.completion.send_replace(Some(result));
        }
    }
}

pub(in super::super) struct RunCompletionGuard(pub(in super::super) Arc<RunCancellation>);

impl Drop for RunCompletionGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum RunHostMode {
    Inline,
    Service,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CliHostRoute {
    LocalUtility,
    InlineHost,
    ServiceHost,
    ServiceProjection,
}

/// Production-owned top-level CLI capability classification used by entry
/// dispatch for host-sensitive projections. The table below remains a
/// qualification matrix covering every command and material mode.
pub(crate) fn classify_cli_host_route(command: &Command) -> CliHostRoute {
    classify_cli_host_route_with_service_selection(command, service_host_explicitly_selected())
}

/// Classify a command without reading process state. Production dispatch
/// supplies explicit ServiceHost selection; tests cover both choices without
/// mutating a shared environment variable.
pub(in super::super) fn classify_cli_host_route_with_service_selection(
    command: &Command,
    service_selected: bool,
) -> CliHostRoute {
    match command {
        Command::Serve { .. } => CliHostRoute::ServiceHost,
        // The rpc adapter runs `run` as its child; the child picks its own host.
        Command::Rpc { .. } => CliHostRoute::InlineHost,
        Command::Run { .. } => {
            if service_selected {
                CliHostRoute::ServiceHost
            } else {
                CliHostRoute::InlineHost
            }
        }
        Command::McpServer { .. } => CliHostRoute::ServiceProjection,
        Command::Remote { .. }
        | Command::Schedule { .. }
        | Command::Browser { .. }
        | Command::Bot { .. }
        | Command::Skill { .. }
        | Command::Learning { .. }
        | Command::Diagnostics { .. }
        | Command::Status { .. }
        | Command::Stop { .. }
        | Command::Ps { .. }
        | Command::Sessions { .. }
        | Command::Agents { .. }
        | Command::Resume { .. }
        | Command::Fork { .. }
        | Command::Session { .. }
        | Command::Logs { .. }
        | Command::Attach { .. }
        | Command::Conduct { .. }
        | Command::Kill { .. }
        | Command::Queue { .. }
        | Command::Import { .. }
        | Command::Handoff { .. }
        | Command::Web { .. }
        | Command::Share { .. }
        | Command::App { .. }
        | Command::Export { .. }
        | Command::Review { .. }
        | Command::Mcp { .. }
        | Command::Plugin { .. }
        | Command::Permission { .. }
        | Command::Provider { .. }
        | Command::Model { .. }
        | Command::LocalModel { .. }
        | Command::Hooks { .. }
        | Command::Toolset { .. }
        | Command::Execution { .. } => CliHostRoute::ServiceProjection,
        Command::Insights { .. } => CliHostRoute::ServiceProjection,
        Command::Spec { command } => match command {
            SpecCommand::Clarify { .. }
            | SpecCommand::Plan { .. }
            | SpecCommand::Checklist { .. }
            | SpecCommand::Implement { .. } => CliHostRoute::ServiceProjection,
            _ => CliHostRoute::LocalUtility,
        },
        Command::Onboard
        | Command::Contract { .. }
        | Command::Login { .. }
        | Command::Logout { .. }
        | Command::Apply { .. }
        | Command::Trust { .. }
        | Command::Doctor { .. }
        | Command::Models { .. }
        | Command::Config { .. }
        | Command::Execpolicy { .. }
        | Command::Features { .. }
        | Command::Debug { .. }
        | Command::Migrate { .. }
        | Command::Info { .. }
        | Command::Completion { .. }
        | Command::Caps { .. }
        | Command::Diff { .. }
        | Command::Discover { .. }
        | Command::Ssh { .. }
        | Command::AcpServer { .. }
        | Command::Help { .. } => CliHostRoute::LocalUtility,
        Command::Recipe { command } => match command {
            RecipeCommand::Run { .. } => {
                if service_selected {
                    CliHostRoute::ServiceHost
                } else {
                    CliHostRoute::InlineHost
                }
            }
            _ => CliHostRoute::LocalUtility,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum HostCapabilityRequirement {
    OrdinaryLocal,
    ExplicitService,
}

impl HostCapabilityRequirement {
    pub(in super::super) const fn host_mode(self) -> RunHostMode {
        match self {
            Self::OrdinaryLocal => RunHostMode::Inline,
            Self::ExplicitService => RunHostMode::Service,
        }
    }
}

pub(in super::super) fn parse_run_host_mode(raw: Option<&str>) -> Result<RunHostMode, String> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some("inline") | Some("local") => {
            Ok(HostCapabilityRequirement::OrdinaryLocal.host_mode())
        }
        Some("service") | Some("daemon") => {
            Ok(HostCapabilityRequirement::ExplicitService.host_mode())
        }
        Some(other) => Err(format!(
            "invalid {name}={other:?}; expected inline or service",
            name = run_host_env()
        )),
    }
}

/// Whether this process's TUI and run presentation use ServiceHost: the
/// operator named it (`{prefix}_RUN_HOST=service`), or a daemon already holds the
/// database lock and answers (cli-and-tui R42, storage-and-state 27: with a
/// daemon running the TUI submits to it and never opens a second writer).
/// Decided once per process, so a TUI never switches host mid-session.
/// Presentation/lifecycle adapters use it to avoid taking daemon
/// presence/discovery leases on the in-process path.
pub(crate) fn service_host_explicitly_selected() -> bool {
    let mut route = HOST_ROUTE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *route.get_or_insert_with(|| {
        let raw = std::env::var(run_host_env()).ok();
        match parse_run_host_mode(raw.as_deref()) {
            Ok(RunHostMode::Service) => true,
            _ => resolve_daemon().is_some(),
        }
    })
}

/// The host route this process decided, `None` until the first question.
pub(in super::super) static HOST_ROUTE: std::sync::Mutex<Option<bool>> =
    std::sync::Mutex::new(None);

/// The value composed once (per context mode) by [`InlineHost::build`] and
/// cached by [`inline_host_initializer`]'s single-flight initializer.
pub(in super::super) type InlineHostState = (api::DaemonState, ());

/// Compose the memory backend for a fresh inline `DaemonState` through the
/// Membrane CLI adapter. Pulse absent resolves to the adapter's `Unavailable`
/// backend: context off with `rightkit_memory_client::membrane::OFF_REASON`, memory save
/// an explicit tool error. Every adapter call carries its own timeout.
pub(in super::super) fn apply_membrane_cli_composition(
    mut state: api::DaemonState,
) -> api::DaemonState {
    state = state.with_membrane(crate::native_transcript_exporter::membrane_backend());
    // Same transcript exporter wiring as ServiceHost; inert when Pulse is absent.
    state = state.with_transcript_exporter(Some(Arc::new(
        crate::native_transcript_exporter::NativeTranscriptExporter::new(),
    )));
    match rightkit_memory_client::backend::native::connect_from_environment() {
        Ok(backend) => {
            state = state.with_memory_backend(backend);
            // Pulse absent connects to the typed unavailable backend; the
            // context is still off and must be reported degraded.
            if rightkit_memory_client::backend::native::context_is_off() {
                state = state.with_context_degraded(
                    rightkit_memory_client::membrane::OFF_REASON.to_string(),
                );
            }
        }
        Err(error) => {
            let reason = rightkit_memory_client::membrane::OFF_REASON.to_string();
            tracing::warn!(host = "inline", error = %error, "Membrane CLI context unavailable; turns run degraded (context off)");
            state = state
                .with_memory_backend(std::sync::Arc::new(
                    rightkit_memory_client::backend::unavailable::UnavailableMemoryBackend::new(
                        error.code(),
                        error.message(),
                    ),
                ))
                .with_context_degraded(reason);
        }
    }
    state
}

/// The process-wide single-flight initializer for the InlineHost composition. Replaces the permanent-failure-caching
/// `OnceLock<Result<...>>` this used to be: a failed attempt is never
/// cached, concurrent callers share one in-flight attempt, and a success
/// is kept for the life of the process.
pub(in super::super) fn inline_host_initializer(
) -> &'static crate::inline_host_init::InlineHostInitializer<InlineHostState> {
    static INIT: OnceLock<crate::inline_host_init::InlineHostInitializer<InlineHostState>> =
        OnceLock::new();
    INIT.get_or_init(Default::default)
}

/// The workspace a `--trust-workspace` call trusts for this run only
/// (headless R8). Set once before the InlineHost is built; never persisted.
/// The `--request-id` of this call (headless R14), used as the first
/// message's idempotency nonce. Set once before the run starts.
pub(in super::super) static RUN_REQUEST_ID: std::sync::OnceLock<String> =
    std::sync::OnceLock::new();

pub(in super::super) static RUN_TRUSTED_WORKSPACE: std::sync::OnceLock<String> =
    std::sync::OnceLock::new();

/// Keep an already-built InlineHost's in-memory trust view in step with the
/// canonical persisted store after an explicit TUI/CLI trust decision.
pub(crate) fn sync_inline_workspace_trust(workspace_root: &str) {
    let key = api::workspace_trust_key(workspace_root);
    if key.is_empty() {
        return;
    }
    let Some((state, _)) = inline_host_initializer().peek() else {
        return;
    };
    let mut store = state
        .workspace_trust_store
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    store.projects.insert(
        key,
        crate::api_stores::WorkspaceTrustRecord {
            trust: "trusted".to_string(),
            approved_by: Some("user".to_string()),
            updated_at: rightkit_agent_engine_protocol::now_iso(),
        },
    );
}

#[derive(Clone)]
pub(in super::super) struct InlineHost {
    pub(in super::super) state: api::DaemonState,
}

impl InlineHost {
    pub(in super::super) fn build() -> Result<InlineHostState, String> {
        // InlineHost owns a session-lifetime Membrane holder while retaining
        // local execution. ServiceHost has an independent holder path.
        let config = load_current_merged_config();
        let db_path = default_db_path().map_err(|error| {
            format!(
                "open inline {app} storage: {error}",
                app = rightkit_agent_config::app_name()
            )
        })?;
        let (storage, migration_report) =
            crate::daemon::migrate::open_with_migration_report(&db_path).map_err(|error| {
                format!(
                    "open inline {app} storage: {error}",
                    app = rightkit_agent_config::app_name()
                )
            })?;
        if migration_report.applied_migrations {
            tracing::info!(
                host = "inline",
                "database migrations applied on inline-host startup"
            );
        }
        // Issue 510: this process shares the account with other in-process hosts, so every
        // session it creates or revives is leased to it first.
        crate::session_lease::enable();
        // A one-shot run killed mid-turn leaves its session `running`; no daemon will stamp it.
        crate::session_startup_recovery::recover_for_inline_host(&storage);

        let mut state = api::DaemonState::new(generate_token())
            .with_runtime_info(0, db_path.clone())
            .with_runtime_middleware_store_path(runtime_middleware_store_path(&db_path))
            .with_recipe_store_path(recipe_store_path(&db_path))
            .with_skillopt_store_path(skillopt_store_path(&db_path))
            .with_spec_store_path(spec_store_path(&db_path))
            .with_storage(api::SharedStorage::new(storage));

        // Seed budget ceilings and iteration limits from config exactly as
        // ServiceHost startup does, so an inline run honours the same
        // `[orchestration.budget]` the daemon would.
        {
            let budget = &config.orchestration.budget;
            let mut s = state.settings.lock().unwrap_or_else(|e| e.into_inner());
            s.per_task_max_usd = budget.per_task_max_usd;
            s.per_goal_max_usd = budget.per_goal_max_usd;
            s.per_session_max_usd = budget.per_session_max_usd;
            s.per_agent_call_max_usd = budget.per_agent_call_max_usd;
            s.max_retries_per_role = budget.max_retries_per_role;
            s.max_wall_clock_minutes = budget.max_wall_clock_minutes;
            s.turn_max_wall_clock_minutes = config.turn.max_wall_clock_minutes.unwrap_or(0);
            s.max_iterations = budget.max_iterations;
            s.max_workers = budget.max_workers;
        }

        // Use the same current provider-resolution contract as ServiceHost.
        // Per-session model selection is still applied by create_session_handler.
        if let Some(mut engine_cfg) = resolve_engine_config(&config, None, None) {
            engine_cfg.fallback_models = config.model.fallback_models.clone();
            state = state.with_engine(engine_cfg);
        }

        // Membrane is Pulse's CLI only (Orthic-Labs/pulse#26); absence is typed-unavailable.
        state = apply_membrane_cli_composition(state);

        if let Err(error) = state.register_provider_extensions() {
            tracing::warn!(host = "inline", error = %error, "provider extension registration unavailable");
        }

        // `--trust-workspace` (headless R8): trusted for this run only. The
        // record lives in this process's memory; nothing is written to the
        // trust store.
        if let Some(root) = RUN_TRUSTED_WORKSPACE.get() {
            let key = api::workspace_trust_key(root);
            if !key.is_empty() {
                state
                    .workspace_trust_store
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .projects
                    .insert(
                        key,
                        crate::api_stores::WorkspaceTrustRecord {
                            trust: "trusted".to_string(),
                            approved_by: Some("--trust-workspace".to_string()),
                            updated_at: rightkit_agent_engine_protocol::now_iso(),
                        },
                    );
            }
        }

        Ok((state, ()))
    }

    /// Resolve InlineHost's composed state through the shared single-flight
    /// initializer (see `inline_host_init.rs`). A cached success
    /// is never rebuilt; a cached
    /// failure is never returned twice -- the next call always retries.
    pub(in super::super) async fn shared() -> Result<Self, String> {
        let (state, ()) = inline_host_initializer().ensure(Self::build).await?;
        Ok(Self { state })
    }

    /// Warm the cached composition without acquiring a
    /// resident lease. Presentation hosts (`EngineTurnHost`) call this as
    /// soon as the TUI starts, so the slow native connect (which can block
    /// for minutes on a cold worker) runs off the first turn's critical
    /// path instead of stalling the first submitted message. `shared()`
    /// still performs its own -- cheap once the cache is warm -- lease
    /// acquisition per call; this only ensures the expensive part is done.
    pub(in super::super) async fn warm() -> Result<Option<String>, String> {
        inline_host_initializer()
            .ensure(Self::build)
            .await
            .map(|(state, _)| state.context_degraded_reason().map(str::to_string))
    }

    /// Read the canonical session projection from InlineHost's existing
    /// composition and durable store. This is a local read-only view; it does
    /// not discover/bind ServiceHost or create another persistence authority.
    pub(in super::super) async fn list_sessions_for_workspace(
        workspace_root: &str,
    ) -> Result<Vec<serde_json::Value>, String> {
        // Never builds: this feeds navigation from the terminal loop, which
        // must not wait on (or retry) a slow context build. Until the state
        // exists the caller shows its local stub.
        let (state, _) = inline_host_initializer()
            .peek()
            .ok_or_else(|| "inline host state is not built yet".to_string())?;
        let AxumJson(rows) = crate::api_sessions::lifecycle::list_sessions(
            AxumState(state),
            AxumQuery(crate::api_sessions::lifecycle::SessionListQuery::default()),
        )
        .await
        .map_err(|status| format!("list inline sessions: HTTP {status}"))?;
        let workspace = std::path::Path::new(workspace_root);
        Ok(rows
            .into_iter()
            .filter(|row| {
                row["workspaceRoot"]
                    .as_str()
                    .is_some_and(|root| api::same_path(root, workspace))
            })
            .collect())
    }

    /// Sessions whose message text matches `query`, from the same full-text search `/sessions/search` runs, called
    /// in-process. `(session id, title, snippet)`, best match first. Never builds.
    pub(in super::super) async fn search_sessions_content(
        query: &str,
    ) -> Vec<(String, String, String)> {
        let Some((state, _)) = inline_host_initializer().peek() else {
            return Vec::new();
        };
        let AxumJson(rows) = crate::api_sessions::lifecycle::search_sessions_handler(
            AxumState(state),
            AxumQuery(crate::api::SessionSearchQuery {
                q: query.to_string(),
                limit: Some(20),
            }),
        )
        .await;
        rows.as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| {
                        let id = row["sessionId"].as_str()?.to_string();
                        let title = row["title"].as_str().unwrap_or_default().to_string();
                        let snippet = row["snippet"].as_str().unwrap_or_default().to_string();
                        Some((id, title, snippet))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every durable session row (all workspaces) from the already-built
    /// inline composition -- the project/chat browser's feed. Never builds.
    pub(in super::super) async fn list_all_sessions() -> Result<Vec<serde_json::Value>, String> {
        let (state, _) = inline_host_initializer()
            .peek()
            .ok_or_else(|| "inline host state is not built yet".to_string())?;
        let AxumJson(rows) = crate::api_sessions::lifecycle::list_sessions(
            AxumState(state),
            AxumQuery(crate::api_sessions::lifecycle::SessionListQuery::default()),
        )
        .await
        .map_err(|status| format!("list inline sessions: HTTP {status}"))?;
        Ok(rows)
    }

    pub(in super::super) async fn ensure_session(
        &self,
        args: &RunArgs,
        session_id: &str,
        workspace_root: &str,
    ) -> Result<(), String> {
        if let Some(existing) = self.state.get_session(session_id) {
            if args.safe_mode && !existing.safe_mode {
                return Err(format!(
                    "safe mode cannot resume unrestricted inline session {session_id}"
                ));
            }
            return Ok(());
        }

        // Issue 510: one writer per session. Refuse here, with the reason, before anything is
        // read or written; the lease is kept until this process exits.
        let lease_id = session_id.to_string();
        tokio::task::spawn_blocking(move || crate::session_lease::hold(&lease_id))
            .await
            .map_err(|error| format!("take the session lock: {error}"))??;

        if let Some(existing) = self
            .state
            .resume_session_with_ws(session_id, Some(workspace_root))
            .await
        {
            if args.safe_mode && !existing.safe_mode {
                return Err(format!(
                    "safe mode cannot resume unrestricted inline session {session_id}"
                ));
            }
            return Ok(());
        }
        // A stored session that was refused must not be reported as an id somebody else has.
        if let Some(refusal) = crate::resume_refusal::take(session_id) {
            return Err(refusal.message(session_id));
        }

        // One canonical mapping from CLI RunArgs -> session admission payload
        // is shared with ServiceHost. Do not let host selection change policy,
        // tool ceilings, safe-mode, model, or workspace semantics.
        let request: api::CreateSession =
            serde_json::from_value(daemon_session_create_body(args, session_id, workspace_root))
                .map_err(|error| format!("build inline session request: {error}"))?;
        crate::api_sessions::lifecycle::create_session_handler(
            AxumState(self.state.clone()),
            AxumJson(request),
        )
        .await
        .map(|_| ())
        .map_err(|status| format!("create inline session {session_id}: HTTP {status} (409: the id is in use, or a stored session with it could not be resumed; the log says why)"))
    }

    /// Submit with an idempotency nonce: the same nonce replays the first
    /// admission and never starts a second turn.
    pub(in super::super) async fn submit_message_with_nonce(
        &self,
        session_id: &str,
        prompt: &str,
        workspace_root: &str,
        attachments: Option<Vec<api::Attachment>>,
        sandbox_grant_prompts: Option<bool>,
        nonce: Option<&str>,
    ) -> Result<i64, String> {
        let request: api::PostMessage = serde_json::from_value(serde_json::json!({
            "text": prompt,
            "workspaceRoot": workspace_root,
            "attachments": attachments,
            "sandboxGrantPrompts": sandbox_grant_prompts,
            "nonce": nonce,
        }))
        .map_err(|error| format!("build inline message request: {error}"))?;
        match crate::api_sessions::messages::post_message(
            AxumState(self.state.clone()),
            AxumPath(session_id.to_string()),
            HeaderMap::new(),
            AxumJson(request),
        )
        .await
        {
            Ok(AxumJson(response)) => Ok(response
                .get("seq")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0)),
            Err((status, AxumJson(error))) => {
                let detail = error
                    .get("detail")
                    .or_else(|| error.get("error"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("inline message admission failed");
                Err(format!("submit inline message: HTTP {status}: {detail}"))
            }
        }
    }

    pub(in super::super) async fn open_event_stream(
        &self,
        session_id: &str,
        after: i64,
        human: bool,
    ) -> Result<InlineEventStream, String> {
        let live = self
            .state
            .get_session(session_id)
            .ok_or_else(|| format!("inline session {session_id} is not live"))?;

        // Match the daemon SSE race-proof ordering: subscribe first, then replay.
        let subscription = if human {
            live.conduit.subscribe_human()
        } else {
            live.conduit.subscribe()
        };
        let mut pending = VecDeque::new();
        match live.conduit.replay_after(after) {
            ConduitReplay::Events(events) => pending.extend(events),
            ConduitReplay::ResyncRequired {
                after_seq,
                oldest_available_seq,
                high_water_mark,
            } => pending.push_back(inline_resync_event(
                session_id,
                after_seq,
                oldest_available_seq,
                high_water_mark,
            )),
        }

        Ok(InlineEventStream {
            live,
            subscription,
            pending,
            last_delivered_seq: after,
        })
    }

    pub(in super::super) async fn events_after(
        &self,
        session_id: &str,
        after: i64,
    ) -> Result<Vec<serde_json::Value>, String> {
        let query = api::AfterQuery {
            after,
            kind: None,
            before: None,
            limit: None,
        };
        match crate::api_sessions::sse::get_events_history_all(
            AxumState(self.state.clone()),
            AxumPath(session_id.to_string()),
            AxumQuery(query),
        )
        .await
        {
            Ok(AxumJson(events)) => events
                .into_iter()
                .map(|event| serde_json::to_value(event).map_err(|error| error.to_string()))
                .collect(),
            Err((status, AxumJson(error))) => Err(format!(
                "read inline event history: HTTP {status}: {}",
                error
                    .get("detail")
                    .or_else(|| error.get("error"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("history unavailable")
            )),
        }
    }

    /// Bounded backwards history page over the durable event log. Reuses
    /// `api_sessions::sse::get_events_history`'s `before`/`limit` scrollback
    /// semantics verbatim: `Storage::events_before` (exclusive `before_seq`
    /// cursor, ascending page order, finite limit), the corrupt-payload /
    /// storage-fault continuity error, and the missing-session distinction.
    /// This never substitutes `events_after` and never materializes the
    /// full log; an exhausted page returns an empty JSON array.
    pub(in super::super) async fn fetch_history(
        &self,
        session_id: &str,
        before_seq: i64,
        limit: usize,
    ) -> Result<serde_json::Value, String> {
        let query = api::AfterQuery {
            after: 0,
            kind: None,
            before: Some(before_seq),
            limit: Some(limit),
        };
        match crate::api_sessions::sse::get_events_history_all(
            AxumState(self.state.clone()),
            AxumPath(session_id.to_string()),
            AxumQuery(query),
        )
        .await
        {
            Ok(AxumJson(events)) => serde_json::to_value(events)
                .map_err(|error| format!("encode inline history page: {error}")),
            Err((status, AxumJson(error))) => Err(format!(
                "read inline history page: HTTP {status}: {}: {}",
                error
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("history_unavailable"),
                error
                    .get("detail")
                    .or_else(|| error.get("error"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("history unavailable")
            )),
        }
    }

    /// Execute one slash command in-process through the same dispatch flow
    /// the ServiceHost `/commands/execute` route uses
    /// (`api_commands::execute_command_on_state`): shared-table name
    /// normalization, daemon executors (`execute_daemon_command`), shared
    /// `CommandRegistry`, then plugin commands. Returns the canonical
    /// `CommandResult` JSON; there is no second command executor.
    pub(in super::super) async fn execute_command(
        &self,
        input: &str,
        session_id: Option<&str>,
        workspace_root: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let result = crate::api_commands::execute_command_in_workspace(
            &self.state,
            input,
            session_id,
            workspace_root.map(str::to_string),
        )
        .await;
        serde_json::to_value(result)
            .map_err(|error| format!("encode inline command result: {error}"))
    }
}

/// Projection used by the standalone MCP presentation. It owns no tool
/// executor: schemas come from the live session's catalog and calls are sent
/// through that session's normal governed external-call seam.
pub(crate) struct InlineMcpProjection {
    pub(in super::super) state: api::DaemonState,
    pub(in super::super) session_id: String,
    pub(in super::super) vendor_grants:
        Mutex<Vec<(String, serde_json::Value, String, std::time::Instant)>>,
}

impl InlineMcpProjection {
    pub(in super::super) async fn for_vendor(
        workspace: &std::path::Path,
        session_id: &str,
        mode: rightkit_agent_policy::PermissionMode,
        control: &RunCancellation,
        helpers_budget_usd: Option<f64>,
    ) -> Result<(Self, InlineEventStream), String> {
        let host = InlineHost::shared().await?;
        // A chat that goes on has its session stored already.
        let known = host.state.get_session(session_id).is_some()
            || host
                .state
                .resume_session_with_ws(session_id, Some(&workspace.to_string_lossy()))
                .await
                .is_some();
        if !known {
            let request = serde_json::from_value(serde_json::json!({
                "id": session_id, "title": "Vendor tools",
                "workspaceRoot": workspace.to_string_lossy(),
                "safeMode": false, "permissionMode": mode, "mcpChannel": "cli",
                // The limit of everything this session's helpers spend.
                "budgetCeilingUsd": helpers_budget_usd,
                // Trusted for this run, the tools work in the folder the CLI was started in.
                "trustWorkspace": RUN_TRUSTED_WORKSPACE.get().is_some(),
            }))
            .map_err(|error| format!("build vendor session: {error}"))?;
            let _ = crate::api_sessions::lifecycle::create_session_handler(
                AxumState(host.state.clone()),
                AxumJson(request),
            )
            .await
            .map_err(|status| format!("create vendor session: HTTP {status}"))?;
        }
        let live = host
            .state
            .get_session(session_id)
            .ok_or("vendor session unavailable")?;
        crate::api_permissions::apply_live_permission_mode(
            &host.state,
            &live,
            mode,
            RUN_TRUSTED_WORKSPACE.get().is_some(),
        )?;
        let stream = host
            .open_event_stream(session_id, live.conduit.current_high_water(), false)
            .await?;
        let projection = Self {
            state: host.state.clone(),
            session_id: session_id.to_string(),
            vendor_grants: Mutex::new(Vec::new()),
        };
        control
            .host
            .set((
                SessionExecutionHost::Inline(Box::new(host)),
                session_id.to_string(),
            ))
            .map_err(|_| "vendor host already bound".to_string())?;
        Ok((projection, stream))
    }

    /// A projection over a fresh read-only session (or a mutating one with `allow_mutate`) on the
    /// shared inline host, for the stand-alone MCP server.
    pub(crate) async fn build(
        workspace: &std::path::Path,
        allow_mutate: bool,
    ) -> Result<Self, String> {
        let host = InlineHost::shared().await?;
        Self::build_with_state_impl(host.state, workspace, allow_mutate).await
    }

    pub(in super::super) async fn build_with_state_impl(
        state: api::DaemonState,
        workspace: &std::path::Path,
        allow_mutate: bool,
    ) -> Result<Self, String> {
        let permission_mode = if allow_mutate { "bypass" } else { "ask" };
        Self::build_with_state_and_mode(state, workspace, allow_mutate, permission_mode).await
    }

    pub(in super::super) async fn build_with_state_and_mode(
        state: api::DaemonState,
        workspace: &std::path::Path,
        allow_mutate: bool,
        permission_mode: &str,
    ) -> Result<Self, String> {
        let session_id = format!("mcp-{}", rightkit_agent_engine_protocol::uuid_v7());
        let toolset = (!allow_mutate).then_some("read-only");
        let request: api::CreateSession = serde_json::from_value(serde_json::json!({
            "id": session_id,
            "title": "MCP stdio",
            "workspaceRoot": workspace.to_string_lossy(),
            "toolset": toolset,
            "safeMode": !allow_mutate,
            "permissionMode": permission_mode,
            "mcpChannel": "cli"
        }))
        .map_err(|error| format!("build inline MCP session request: {error}"))?;
        crate::api_sessions::lifecycle::create_session_handler(
            AxumState(state.clone()),
            AxumJson(request),
        )
        .await
        .map(|_| ())
        .map_err(|status| format!("create inline MCP session: HTTP {status}"))?;
        Ok(Self {
            state,
            session_id,
            vendor_grants: Mutex::new(Vec::new()),
        })
    }

    pub(crate) async fn permission_prompt(
        &self,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let input = request
            .get("input")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let name = request
            .get("tool_name")
            .and_then(serde_json::Value::as_str)
            .and_then(|name| {
                name.strip_prefix(&format!("mcp__{app}__", app = crate::host_identity::app()))
            });
        let Some(name) = name.filter(|name| *name != "permission_prompt") else {
            return Ok(
                serde_json::json!({"behavior": "deny", "message": format!("Only {app} tools are permitted", app = rightkit_agent_config::app_name())}),
            );
        };
        if !input.is_object() {
            return Ok(serde_json::json!({"behavior": "deny", "message": "Invalid tool input"}));
        }
        {
            let mut grants = self
                .vendor_grants
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            grants.retain(|(_, _, _, issued)| issued.elapsed().as_secs() < 300);
            if grants
                .iter()
                .any(|(tool, args, _, _)| tool == name && args == &input)
            {
                return Ok(
                    serde_json::json!({"behavior": "deny", "message": "Identical approval is already awaiting execution"}),
                );
            }
        }
        let call_id = format!(
            "mcp:{}:{}",
            self.session_id,
            rightkit_agent_engine_protocol::uuid_v7()
        );
        let tool = crate::mcp_server::session_tool_for(name);
        let result = self
            .dispatch_call(call_id.clone(), tool, input.clone(), true)
            .await?;
        if result.is_error {
            return Ok(serde_json::json!({"behavior": "deny", "message": result.content}));
        }
        let mut grants = self
            .vendor_grants
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        grants.retain(|(_, _, _, issued)| issued.elapsed().as_secs() < 300);
        if grants.len() >= 64 {
            return Ok(
                serde_json::json!({"behavior": "deny", "message": "Too many outstanding approvals"}),
            );
        }
        grants.push((
            name.to_string(),
            input.clone(),
            call_id,
            std::time::Instant::now(),
        ));
        Ok(serde_json::json!({"behavior": "allow", "updatedInput": input}))
    }

    pub(crate) async fn tools(&self) -> Result<Vec<serde_json::Value>, String> {
        // Session creation starts the engine task asynchronously. Wait briefly for its
        // creation-time catalog closure to bind before publishing MCP schemas.
        for _ in 0..200 {
            let live = self
                .state
                .get_session(&self.session_id)
                .ok_or_else(|| "inline MCP session is no longer live".to_string())?;
            if let Some(registry) = live.tool_catalog.snapshot() {
                return Ok(registry
                    .all()
                    .iter()
                    .map(|tool| {
                        let mut listed = serde_json::json!({
                            "name": tool.name(),
                            "description": tool.description(),
                            // One schema without `"type": "object"` makes an older Claude Code drop
                            // the whole list.
                            "inputSchema": rightkit_llm::agent_providers::anthropic_client::normalized_input_schema(Some(&tool.input_schema())),
                            "annotations": { "readOnlyHint": tool.is_read_only() }
                        });
                        // A client that loads tools on demand still starts with these.
                        if rightkit_agent_coding_tools::registry::is_core_tool(tool.name()) {
                            listed["_meta"] = serde_json::json!({"anthropic/alwaysLoad": true});
                        }
                        listed
                    })
                    .collect());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Err("inline MCP tool catalog is unavailable".to_string())
    }

    /// The roles the user gave their own model, with it: `(role, model)`, sorted.
    pub(crate) fn workers(&self) -> Vec<(String, String)> {
        let split_available =
            crate::model_policy::split_entitled(|feature| self.state.has_license_feature(feature));
        let Some(live) = self.state.get_session(&self.session_id) else {
            return Vec::new();
        };
        let config = crate::daemon_state::load_workspace_config_granted(
            std::path::Path::new(&live.workspace_root),
            crate::daemon_state::session_config_granted(&self.session_id),
        );
        crate::model_policy::configured_workers(&config, split_available)
    }

    pub(crate) async fn call(
        &self,
        request_id: &serde_json::Value,
        name: &str,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let call_id = {
            let mut grants = self
                .vendor_grants
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            grants.retain(|(_, _, _, issued)| issued.elapsed().as_secs() < 300);
            grants
                .iter()
                .position(|(tool, input, _, _)| tool == name && input == &arguments)
                .map(|index| grants.remove(index).2)
                .unwrap_or_else(|| {
                    format!(
                        "mcp:{}:{}",
                        self.session_id,
                        request_id
                            .as_str()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| request_id.to_string())
                    )
                })
        };
        let result = if name == "delegate" && arguments.get("tasks").is_some() {
            self.delegate_many(call_id, &arguments).await?
        } else {
            let name = crate::mcp_server::session_tool_for(name);
            self.dispatch_call(call_id, name, arguments, false).await?
        };
        Ok(serde_json::json!({
            "content": [{"type": "text", "text": result.content}],
            "isError": result.is_error
        }))
    }

    /// `delegate` with `tasks`: the session runs a CLI's tool calls one at a time, so blocking
    /// helpers would queue. Each helper is started in the background, which holds it until one of
    /// the session's concurrent slots is free, and one wait then collects every report.
    async fn delegate_many(
        &self,
        call_id: String,
        arguments: &serde_json::Value,
    ) -> Result<rightkit_agent_coding_tools::ToolResult, String> {
        const MOST_TASKS: usize = 30;
        // Claude Code refuses a tool result over about 25,000 tokens.
        const MOST_REPORT_BYTES: usize = 60_000;
        let tasks = arguments["tasks"]
            .as_array()
            .filter(|tasks| !tasks.is_empty() && tasks.len() <= MOST_TASKS)
            .ok_or_else(|| format!("delegate: `tasks` must hold 1 to {MOST_TASKS} texts"))?;
        let mut started = Vec::new();
        let mut refused = String::new();
        for (index, task) in tasks.iter().enumerate() {
            let spawn =
                serde_json::json!({"role": arguments["role"], "task": task, "background": true});
            let result = self
                .dispatch_call(format!("{call_id}:{index}"), "spawn_subagent", spawn, false)
                .await?;
            match serde_json::from_str::<serde_json::Value>(result.content.trim())
                .ok()
                .and_then(|value| value["agentId"].as_str().map(str::to_string))
            {
                Some(id) => started.push(id),
                None => {
                    refused.push_str(&format!("\ntask {index} did not start: {}", result.content))
                }
            }
        }
        if started.is_empty() {
            return Err(format!("delegate: no helper started.{refused}"));
        }
        let wait = serde_json::json!({"agentPaths": started});
        let mut result = self
            .dispatch_call(format!("{call_id}:wait"), "wait_for_subagents", wait, false)
            .await?;
        let mut end = MOST_REPORT_BYTES.min(result.content.len());
        while !result.content.is_char_boundary(end) {
            end -= 1;
        }
        if end < result.content.len() {
            result.content.truncate(end);
            result
                .content
                .push_str("\n[reports cut here; ask for shorter ones]");
        }
        result.content.push_str(&refused);
        Ok(result)
    }

    pub(in super::super) async fn dispatch_call(
        &self,
        call_id: String,
        name: &str,
        arguments: serde_json::Value,
        permission_only: bool,
    ) -> Result<rightkit_agent_coding_tools::ToolResult, String> {
        let live = self
            .state
            .get_session(&self.session_id)
            .ok_or_else(|| "inline MCP session is no longer live".to_string())?;
        let sender = live
            .driver_tool_tx
            .as_ref()
            .ok_or_else(|| "inline MCP governed executor is unavailable".to_string())?;
        let (response, receiver) = tokio::sync::oneshot::channel();
        sender
            .send(crate::api::DriverToolRequest {
                permission_only,
                details: None,
                call: ToolCall {
                    extra_content: None,
                    id: call_id,
                    name: name.to_string(),
                    arguments_json: arguments.to_string(),
                },
                response,
            })
            .await
            .map_err(|_| "inline MCP governed executor stopped".to_string())?;
        receiver
            .await
            .map_err(|_| "inline MCP governed executor dropped its result".to_string())
    }
}

/// Host-composed MCP child-process launcher shared by daemon reloads and the
/// inline MCP execution host. Callers fail closed when resource authority is
/// unavailable; no presentation surface gets a native-launch fallback.
pub(crate) fn governed_mcp_process_launcher(
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    let governor =
        rightkit_agent_coding_tools::process_resource_authority::require_process_resource_governor(
        )
        .map_err(|error| format!("MCP process authority unavailable: {error}"))?;
    Ok(Arc::new(
        rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
            // MCP callers declare confinement through ProcessLaunchContext.
            // Honor normal-mode launches & fail closed for required sandboxing.
            rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter,
            governor,
            rightkit_agent_coding_tools::process_resource_authority::ResourceKind::Mcp,
            true,
        ),
    ))
}

/// Host-composed launcher for plugin child processes. The native adapter keeps
/// delivery sandbox preparation intact; governor admission remains attached to
/// returned child until wait/cancel/drop completes.
pub(crate) fn governed_child_process_launcher(
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    governed_launcher(rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter)
}

/// [`governed_child_process_launcher`] whose confined child may write `folders`, each a resolved path
/// and one of them the sandbox root: refused when a link took the place of one. `named` is one more
/// folder, which a person named; Windows grants none.
pub(crate) fn governed_child_process_launcher_settled(
    folders: Vec<std::path::PathBuf>,
    named: Option<&std::path::Path>,
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    let adapter = rightkit_agent_coding_tools::shell::WriteGrantSandboxAdapter::settled(folders);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(folder) = named {
        return governed_launcher(adapter.granting(folder));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    if named.is_some() {
        return Err("a folder outside the workspace cannot be granted here".to_string());
    }
    governed_launcher(adapter)
}

pub(in super::super) fn governed_launcher(
    adapter: impl rightkit_sandbox::execution::ProcessLaunchAdapter + 'static,
) -> Result<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>, String> {
    let governor =
        rightkit_agent_coding_tools::process_resource_authority::require_process_resource_governor(
        )
        .map_err(|error| format!("child-process authority unavailable: {error}"))?;
    Ok(Arc::new(
        rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
            adapter,
            governor,
            rightkit_agent_coding_tools::process_resource_authority::ResourceKind::ChildProcess,
            true,
        ),
    ))
}

#[derive(Clone)]
pub(in super::super) struct ServiceHost {
    pub(in super::super) client: Arc<DaemonSessionClient>,
    pub(in super::super) context_degraded_reason: Option<String>,
    /// R26: who hosted Membrane's resident when this host connected. A snapshot;
    /// [`SessionExecutionHost::refresh_context_host`] reads it again.
    pub(in super::super) context_host: Option<String>,
}

impl ServiceHost {
    pub(in super::super) async fn connect() -> Result<Self, String> {
        let (base_url, token) = crate::cli_presence::resolve_daemon_or_autostart()
            .await
            .ok_or_else(|| {
                format!(
                    "No running ServiceHost found and automatic start failed. Start one with `{app} serve`.",
                    app = crate::host_identity::app()
                )
            })?;
        Ok(Self::with_daemon(base_url, token).await)
    }

    pub(in super::super) async fn with_daemon(base_url: String, token: String) -> Self {
        let client = Arc::new(DaemonSessionClient::new(base_url, token));
        let (context_degraded_reason, context_host) = client
            .context_reason_and_host()
            .await
            .unwrap_or((None, None));
        Self {
            client,
            context_degraded_reason,
            context_host,
        }
    }
}

/// R13 (headless-cli.md section 2.6) and cli-and-tui R42: an in-process host
/// writes the database only while it holds the daemon's single-instance lock,
/// so a CLI call and a daemon never write at once. The lock is taken once and
/// held for the rest of the process. `Err` names why nothing may run.
pub(in super::super) fn hold_inline_writer_lock() -> Result<(), String> {
    match try_hold_inline_writer_lock()? {
        None => Ok(()),
        Some(held_elsewhere) => Err(held_elsewhere),
    }
}

/// [`hold_inline_writer_lock`] that tells contention apart: `Ok(None)` means
/// the lock is held here, `Ok(Some(message))` means another process holds it.
pub(in super::super) fn try_hold_inline_writer_lock() -> Result<Option<String>, String> {
    static HELD: std::sync::Mutex<Option<crate::daemon::ownership::OwnershipLock>> =
        std::sync::Mutex::new(None);
    let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if held.is_some() {
        return Ok(None);
    }
    let path = crate::daemon::ownership::default_lockfile_path().ok_or_else(|| {
        format!(
            "the {app} state root is unavailable, so the database lock has no location",
            app = rightkit_agent_config::app_name()
        )
    })?;
    // Issue 510: shared. In-process hosts run side by side (one writer per session, see
    // `session_lease`); only a `serve` daemon, which takes the lock exclusively, is in the way.
    match crate::daemon::ownership::OwnershipLock::acquire_shared(&path) {
        Ok(Some(lock)) => {
            *held = Some(lock);
            Ok(None)
        }
        Ok(None) => {
            let owner = crate::daemon::ownership::read_lockfile_pid(&path)
                .map(|pid| format!("process {pid}"))
                .unwrap_or_else(|| "another process".to_string());
            let app = rightkit_agent_config::app_name();
            Ok(Some(format!(
                "{owner} holds the {app} database lock {} for itself (a {app} daemon that is starting or stopping, or an older {app} run) and no daemon answers; nothing was run, retry when it exits",
                path.display()
            )))
        }
        Err(error) => Err(format!(
            "cannot take the {app} database lock {}: {error}",
            path.display(),
            app = rightkit_agent_config::app_name()
        )),
    }
}

/// Take the account lock shared (`Ok(None)`), or, while a process holds it for itself (a daemon
/// starting or stopping, or a run of a build from before issue 510), poll until it is released or
/// a daemon answers (`Ok(Some(..))`). After the bounded wait the lock error stands.
pub(in super::super) async fn wait_for_inline_writer_lock_or_daemon(
) -> Result<Option<(String, String)>, String> {
    // Issue 510: in-process runs no longer take turns, so this wait only covers a daemon that
    // is starting or draining, and a run of an older build that still holds the lock for
    // itself. The wait stays bounded so a holder that never exits cannot hang a caller for
    // ever; `{prefix}_LOCK_WAIT_SECS` changes the bound.
    let wait_secs = std::env::var(rightkit_agent_config::env_name("LOCK_WAIT_SECS"))
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(600);
    let started = std::time::Instant::now();
    let deadline = started + std::time::Duration::from_secs(wait_secs);
    let mut announced = false;
    loop {
        let Some(held_elsewhere) = try_hold_inline_writer_lock()? else {
            return Ok(None);
        };
        if let Some(daemon) = resolve_daemon() {
            return Ok(Some(daemon));
        }
        if std::time::Instant::now() >= deadline {
            return Err(held_elsewhere);
        }
        if !announced && started.elapsed() >= std::time::Duration::from_secs(2) {
            announced = true;
            eprintln!(
                "{slug}: another {app} process holds the database lock for itself; waiting for it to finish (up to {wait_secs} s)",
                slug = rightkit_agent_config::host_slug(),
                app = rightkit_agent_config::app_name()
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

#[derive(Clone)]
pub(in super::super) enum SessionExecutionHost {
    Inline(Box<InlineHost>),
    Service(ServiceHost),
}

impl SessionExecutionHost {
    /// The inline host if its composed state is already built -- never builds
    /// one. A read-only presentation poll has nothing to read before the
    /// state exists, and must not wait on (or retry) a slow context build.
    pub(in super::super) fn select_if_ready() -> Option<Self> {
        let raw = std::env::var(run_host_env()).ok();
        parse_run_host_mode(raw.as_deref()).ok()?;
        if service_host_explicitly_selected() {
            return None;
        }
        inline_host_initializer()
            .peek()
            .map(|(state, _source)| Self::Inline(Box::new(InlineHost { state })))
    }

    /// The host a session operation of the open TUI (rewind, undo, redo) goes
    /// through: the daemon when the TUI submits to one, else the in-process
    /// host once it is built.
    pub(in super::super) async fn for_session_ops() -> Result<Self, String> {
        if service_host_explicitly_selected() {
            return Ok(Self::Service(ServiceHost::connect().await?));
        }
        Self::select_if_ready().ok_or_else(|| "the session has not started yet".to_string())
    }

    pub(in super::super) async fn session_snapshot(
        &self,
        session_id: &str,
    ) -> Result<Option<serde_json::Value>, String> {
        let rows = match self {
            Self::Inline(host) => {
                let AxumJson(rows) = crate::api_sessions::lifecycle::list_sessions(
                    AxumState(host.state.clone()),
                    AxumQuery(crate::api_sessions::lifecycle::SessionListQuery::one(
                        session_id,
                    )),
                )
                .await
                .map_err(|status| format!("list inline sessions: HTTP {status}"))?;
                rows
            }
            Self::Service(host) => host.client.list_sessions().await?,
        };
        Ok(rows
            .into_iter()
            .find(|row| row["id"].as_str() == Some(session_id)))
    }

    pub(in super::super) async fn get_session_agents(
        &self,
        session_id: &str,
    ) -> Result<Vec<serde_json::Value>, String> {
        match self {
            Self::Inline(host) => {
                let AxumJson(rows) = crate::api_sessions::orchestration::get_session_agents(
                    AxumState(host.state.clone()),
                    AxumPath(session_id.to_string()),
                )
                .await
                .map_err(|status| format!("read inline agent roster: HTTP {status}"))?;
                rows.as_array()
                    .cloned()
                    .ok_or_else(|| "agent roster is not an array".to_string())
            }
            Self::Service(host) => host.client.get_session_agents(session_id).await,
        }
    }

    pub(in super::super) async fn update_route(
        &self,
        session_id: &str,
        model: &str,
        provider_id: Option<&str>,
        effort: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        self.patch_route(session_id, model, provider_id, effort)
            .await?;
        self.session_snapshot(session_id)
            .await?
            .ok_or_else(|| format!("session {session_id} disappeared after route update"))
    }

    /// The route PATCH alone: applies to a live session, or to the stored row
    /// so the next resume uses it.
    /// `run` on a chat that is already there, with `--model`, `--provider` or `--effort`: switch
    /// the chat to what was named. The chat used to keep what it had and say nothing. `row` is
    /// the chat as it was before this run.
    pub(crate) async fn apply_named_route(
        &self,
        args: &RunArgs,
        session_id: &str,
        row: &serde_json::Value,
    ) -> Result<(), String> {
        let named = |value: &Option<String>| {
            value
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let (mut model, mut provider, effort) = (
            named(&args.model),
            named(&args.provider),
            named(&args.effort),
        );
        // `route::model` names both; the switch takes them apart, as the create does.
        if let Some((route, bare)) = model.clone().as_deref().and_then(|m| m.split_once("::")) {
            provider.get_or_insert_with(|| route.to_string());
            model = Some(bare.to_string());
        }
        let has = |key: &str| {
            row.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let differs = model.is_some() && model != has("model")
            || provider.is_some() && provider != has("providerId")
            || effort.is_some() && effort != has("effort");
        if differs {
            let mut body = serde_json::Map::new();
            for (key, value) in [
                ("model", model),
                ("providerId", provider),
                ("effort", effort),
            ] {
                if let Some(value) = value {
                    body.insert(key.to_string(), serde_json::Value::String(value));
                }
            }
            self.patch_route_body(session_id, serde_json::Value::Object(body))
                .await?;
        }
        Ok(())
    }

    pub(in super::super) async fn patch_route(
        &self,
        session_id: &str,
        model: &str,
        provider_id: Option<&str>,
        effort: Option<&str>,
    ) -> Result<(), String> {
        let body = serde_json::json!({"model": model, "providerId": provider_id, "effort": effort});
        self.patch_route_body(session_id, body).await
    }

    /// [`Self::patch_route`] with the body as it is sent: an absent field keeps what the
    /// session has.
    async fn patch_route_body(
        &self,
        session_id: &str,
        body: serde_json::Value,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => {
                let request = serde_json::from_value(body)
                    .map_err(|error| format!("build route update: {error}"))?;
                let _ = crate::api_sessions::lifecycle::patch_session(
                    AxumState(host.state.clone()),
                    AxumPath(session_id.to_owned()),
                    HeaderMap::new(),
                    AxumJson(request),
                )
                .await
                .map_err(|status| format!("update inline route: HTTP {status}"))?;
            }
            Self::Service(host) => {
                host.client.patch_route(session_id, &body).await?;
            }
        }
        Ok(())
    }

    /// Goal control (`/goal`) over the same handlers the daemon routes use.
    /// `op`: `get|set|edit|pause|resume|clear`. `text` is the goal text for
    /// `set`/`edit`. Returns the route's JSON body.
    pub(in super::super) async fn goal_op(
        &self,
        session_id: &str,
        op: &str,
        text: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let body = serde_json::json!({ "text": text });
        match self {
            Self::Inline(host) => {
                let state = AxumState(host.state.clone());
                let id = AxumPath(session_id.to_owned());
                let fail = |status: axum::http::StatusCode| format!("goal {op}: HTTP {status}");
                let result = match op {
                    "get" => crate::api_sessions::messages::get_goal_snapshot(state, id).await,
                    "clear" => {
                        crate::api_sessions::messages::clear_goal(state, id, HeaderMap::new()).await
                    }
                    "pause" => {
                        crate::api_sessions::messages::pause_goal(state, id, HeaderMap::new()).await
                    }
                    "resume" => {
                        crate::api_sessions::messages::resume_goal(state, id, HeaderMap::new())
                            .await
                    }
                    "set" => {
                        let request = serde_json::from_value(body)
                            .map_err(|error| format!("build goal request: {error}"))?;
                        crate::api_sessions::messages::set_goal(
                            state,
                            id,
                            HeaderMap::new(),
                            AxumJson(request),
                        )
                        .await
                    }
                    "edit" => {
                        let request = serde_json::from_value(body)
                            .map_err(|error| format!("build goal edit: {error}"))?;
                        crate::api_sessions::messages::edit_goal(
                            state,
                            id,
                            HeaderMap::new(),
                            AxumJson(request),
                        )
                        .await
                    }
                    other => return Err(format!("unknown goal operation `{other}`")),
                };
                result.map(|AxumJson(value)| value).map_err(fail)
            }
            Self::Service(host) => host.client.goal_op(session_id, op, &body).await,
        }
    }

    pub(in super::super) async fn session_action(
        &self,
        action: &str,
        session_id: &str,
        value: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        match self {
            Self::Service(host) => host.client.session_action(action, session_id, value).await,
            Self::Inline(host) => {
                let state = AxumState(host.state.clone());
                let path = AxumPath(session_id.to_owned());
                match action {
                    "rename" => {
                        let body = serde_json::from_value(
                            serde_json::json!({"title": value.unwrap_or_default()}),
                        )
                        .map_err(|error| format!("build rename request: {error}"))?;
                        crate::api_sessions::lifecycle::patch_session(
                            state,
                            path,
                            HeaderMap::new(),
                            AxumJson(body),
                        )
                        .await
                        .map(|AxumJson(json)| json)
                        .map_err(|status| format!("rename session: HTTP {status}"))
                    }
                    "archive" => {
                        crate::api_sessions::lifecycle::update_session_lifecycle_status(
                            &host.state,
                            session_id,
                            "archived",
                        )
                        .await
                        .map_err(|status| {
                            if status == axum::http::StatusCode::NOT_FOUND {
                                // A chat is stored with its first message; before that there is nothing to archive.
                                "Nothing to archive yet: this chat has no saved messages. Send a message first.".to_string()
                            } else {
                                format!("archive session: HTTP {status}")
                            }
                        })?;
                        Ok(serde_json::json!({"id":session_id,"status":"archived"}))
                    }
                    "delete" => crate::api_sessions::lifecycle::delete_session_handler(
                        state,
                        path,
                        HeaderMap::new(),
                    )
                    .await
                    .map(|AxumJson(json)| json)
                    .map_err(|status| format!("delete session: HTTP {status}")),
                    "fork" | "fork_back" | "fork_into" => {
                        let request = if action == "fork_back" {
                            serde_json::json!({
                                "turnsBack": value.and_then(|n| n.trim().parse::<usize>().ok())
                            })
                        } else if action == "fork_into" {
                            serde_json::json!({"workspaceRoot": value})
                        } else {
                            serde_json::json!({"title": value})
                        };
                        let body = serde_json::from_value(request)
                            .map_err(|error| format!("build fork request: {error}"))?;
                        crate::api_sessions::lifecycle::fork_session_handler(
                            state,
                            path,
                            HeaderMap::new(),
                            AxumJson(body),
                        )
                        .await
                        .map(|AxumJson(json)| json)
                        .map_err(|status| format!("fork session: HTTP {status}"))
                    }
                    "export" => {
                        let query = serde_json::from_value(
                            serde_json::json!({"format":value.unwrap_or("md")}),
                        )
                        .map_err(|error| format!("build export query: {error}"))?;
                        crate::api_sessions::export::export_session_handler(
                            state,
                            path,
                            AxumQuery(query),
                        )
                        .await
                        .map(|AxumJson(json)| json)
                        .map_err(|status| format!("export session: HTTP {status}"))
                    }
                    _ => Err(format!("unsupported session action `{action}`")),
                }
            }
        }
    }

    pub(in super::super) async fn insights(
        &self,
        workspace_root: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let body = serde_json::json!({
            "sessionIds": [],
            "workspaceRoot": workspace_root,
            "scope": "workspace",
            "minRecurrence": 2,
        });
        match self {
            Self::Service(host) => host.client.adapt_insights(&body).await,
            Self::Inline(host) => {
                let request = serde_json::from_value(body)
                    .map_err(|error| format!("build Insights request: {error}"))?;
                crate::api_runtime::post_adapt_insights(
                    AxumState(host.state.clone()),
                    AxumJson(request),
                )
                .await
                .map(|AxumJson(value)| value)
                .map_err(|(status, AxumJson(detail))| {
                    format!("Adapt insights: HTTP {status}: {detail}")
                })
            }
        }
    }

    pub(in super::super) async fn hooks_status(&self) -> Result<serde_json::Value, String> {
        match self {
            Self::Inline(_) => crate::hooks::current_hook_status_value(),
            Self::Service(host) => host.client.hooks_status().await,
        }
    }

    pub(in super::super) async fn worktree_action(
        &self,
        action: &str,
        workspace_root: &str,
        args: &[&str],
    ) -> Result<serde_json::Value, String> {
        let body = match action {
            "list" => serde_json::json!({"workspaceRoot": workspace_root}),
            "add" => {
                let Some(branch) = args.first() else {
                    return Err("usage: /worktree add <branch> [base] [path]".into());
                };
                serde_json::json!({"workspaceRoot":workspace_root,"branch":branch,"base":args.get(1),"path":args.get(2)})
            }
            "remove" => {
                let Some(path) = args.first() else {
                    return Err("usage: /worktree remove <path>".into());
                };
                let active = std::path::PathBuf::from(workspace_root).canonicalize().ok();
                let requested = std::path::PathBuf::from(path);
                let requested = if requested.is_absolute() {
                    requested
                } else {
                    std::path::PathBuf::from(workspace_root).join(requested)
                };
                if active.is_some() && requested.canonicalize().ok().as_ref() == active.as_ref() {
                    return Err("refusing to remove the active workspace worktree".into());
                }
                serde_json::json!({"workspaceRoot":workspace_root,"path":path})
            }
            _ => return Err("usage: /worktree <list|add|remove>".into()),
        };
        match self {
            Self::Service(host) => host.client.worktree_action(action, &body).await,
            Self::Inline(host) => match action {
                "list" => {
                    let query = serde_json::from_value(body)
                        .map_err(|error| format!("build worktree query: {error}"))?;
                    crate::api_delivery::list_worktrees_handler(
                        AxumState(host.state.clone()),
                        AxumQuery(query),
                    )
                    .await
                    .map(|AxumJson(value)| value)
                    .map_err(|status| format!("list worktrees: HTTP {status}"))
                }
                "add" => {
                    let request = serde_json::from_value(body)
                        .map_err(|error| format!("build worktree request: {error}"))?;
                    crate::api_delivery::create_worktree_handler(
                        AxumState(host.state.clone()),
                        HeaderMap::new(),
                        AxumJson(request),
                    )
                    .await
                    .map(|AxumJson(value)| value)
                    .map_err(|status| format!("add worktree: HTTP {status}"))
                }
                "remove" => {
                    let request = serde_json::from_value(body)
                        .map_err(|error| format!("build worktree request: {error}"))?;
                    crate::api_delivery::remove_worktree_handler(
                        AxumState(host.state.clone()),
                        HeaderMap::new(),
                        AxumJson(request),
                    )
                    .await
                    .map(|AxumJson(value)| value)
                    .map_err(|status| format!("remove worktree: HTTP {status}"))
                }
                _ => Err(format!("unsupported worktree action `{action}`")),
            },
        }
    }

    pub(in super::super) async fn resolve_approval(
        &self,
        session_id: &str,
        tool_call_id: &str,
        approved: bool,
    ) -> Result<(), String> {
        self.resolve_approval_body(
            session_id,
            serde_json::json!({
                "toolCallId": tool_call_id, "approved": approved,
            }),
        )
        .await
    }

    pub(in super::super) async fn resolve_approval_decision(
        &self,
        session_id: &str,
        tool_call_id: &str,
        decision: rightkit_agent_engine_protocol::ReviewDecision,
    ) -> Result<(), String> {
        self.resolve_approval_body(session_id, serde_json::json!({
            "toolCallId": tool_call_id, "approved": decision.is_approved(), "decision": decision,
        })).await
    }

    pub(in super::super) async fn resolve_approval_body(
        &self,
        session_id: &str,
        response: serde_json::Value,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => {
                let body = serde_json::from_value(response)
                    .map_err(|error| format!("build approval response: {error}"))?;
                crate::api_sessions::approvals::resolve_tool_approval(
                    AxumState(host.state.clone()),
                    AxumPath(session_id.to_owned()),
                    HeaderMap::new(),
                    None,
                    AxumJson(body),
                )
                .await
                .map_err(|status| format!("resolve inline approval: HTTP {status}"))
                .and_then(|AxumJson(answer)| {
                    crate::api_sessions::approvals::refused_by_change(&answer)
                })
            }
            Self::Service(host) => {
                let answer = host
                    .client
                    .respond_interaction_with_answer(session_id, "/tool-approval", &response)
                    .await?;
                crate::api_sessions::approvals::refused_by_change(&answer)
            }
        }
    }

    pub(in super::super) async fn permission_rules(
        &self,
        session_id: &str,
    ) -> Result<Vec<(String, String)>, String> {
        match self {
            Self::Inline(host) => {
                let session = crate::api_permissions::list_permission_rules_handler(
                    AxumState(host.state.clone()),
                    AxumPath(session_id.to_owned()),
                )
                .await
                .map_err(|status| format!("read session permission rules: HTTP {status}"))?
                .0;
                let persistent = crate::api_permissions::list_persistent_permission_rules_handler(
                    AxumState(host.state.clone()),
                    AxumQuery(crate::api_permissions::PersistentPermissionRuleQuery {
                        scope: Some("all".to_string()),
                        ..Default::default()
                    }),
                )
                .await
                .map_err(|status| format!("read persistent permission rules: HTTP {status}"))?
                .0;
                Ok(permission_rule_pairs(&session, &persistent))
            }
            Self::Service(host) => host.client.permission_rules(session_id).await,
        }
    }

    pub(in super::super) async fn install_permission_rule(
        &self,
        session_id: &str,
        pattern: &str,
        workspace_root: &str,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => {
                let _ = crate::api_permissions::add_permission_rule_handler(
                    AxumState(host.state.clone()),
                    AxumPath(session_id.to_owned()),
                    HeaderMap::new(),
                    AxumJson(
                        serde_json::from_value(
                            serde_json::json!({"pattern": pattern, "effect": "allow"}),
                        )
                        .map_err(|error| format!("build permission rule: {error}"))?,
                    ),
                )
                .await
                .map_err(|status| format!("install session permission rule: HTTP {status}"))?;
                crate::api_permissions::add_persistent_permission_rule_handler(
                    AxumState(host.state.clone()),
                    HeaderMap::new(),
                    AxumJson(serde_json::from_value(serde_json::json!({
                        "scope": "project", "workspaceRoot": workspace_root, "pattern": pattern, "effect": "allow"
                    })).map_err(|error| format!("build permission rule: {error}"))?),
                )
                .await
                .map(|_| ())
                .map_err(|status| format!("install project permission rule: HTTP {status}"))
            }
            Self::Service(host) => {
                host.client
                    .install_permission_rule(session_id, pattern, workspace_root)
                    .await
            }
        }
    }

    pub(in super::super) async fn resolve_credential_request(
        &self,
        session_id: &str,
        tool_call_id: &str,
        action: &str,
        secret: Option<&str>,
    ) -> Result<(), String> {
        let body =
            serde_json::json!({"toolCallId": tool_call_id, "action": action, "value": secret});
        match self {
            Self::Inline(host) => crate::api_sessions::credentials::resolve_credential_request(
                AxumState(host.state.clone()),
                AxumPath(session_id.to_owned()),
                HeaderMap::new(),
                AxumJson(
                    serde_json::from_value(body)
                        .map_err(|error| format!("build credential response: {error}"))?,
                ),
            )
            .await
            .map(|_| ())
            .map_err(|status| format!("resolve inline credential request: HTTP {status}")),
            Self::Service(host) => {
                host.client
                    .resolve_credential_request(session_id, &body)
                    .await
            }
        }
    }

    pub(in super::super) async fn resolve_mcp_elicitation(
        &self,
        session_id: &str,
        request_id: &str,
        action: rightkit_agent_engine_protocol::ElicitationAction,
        content: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let body =
            serde_json::json!({"requestId": request_id, "action": action, "content": content});
        match self {
            Self::Inline(host) => crate::api_sessions::elicitation::resolve_elicitation(
                AxumState(host.state.clone()),
                AxumPath(session_id.to_owned()),
                HeaderMap::new(),
                AxumJson(
                    serde_json::from_value(body)
                        .map_err(|error| format!("build elicitation response: {error}"))?,
                ),
            )
            .await
            .map(|_| ())
            .map_err(|status| format!("resolve inline MCP elicitation: HTTP {status}")),
            Self::Service(host) => host.client.resolve_mcp_elicitation(session_id, &body).await,
        }
    }

    pub(in super::super) async fn answer_question(
        &self,
        session_id: &str,
        question_id: &str,
        answers: serde_json::Value,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => crate::api_sessions::approvals::answer_question(
                AxumState(host.state.clone()),
                AxumPath(session_id.to_owned()),
                HeaderMap::new(),
                AxumJson(crate::api::AnswerQuestion {
                    question_id: question_id.to_owned(),
                    answers,
                }),
            )
            .await
            .map(|_| ())
            .map_err(|status| format!("answer inline question: HTTP {status}")),
            Self::Service(host) => {
                host.client
                    .respond_interaction(
                        session_id,
                        "/answer-question",
                        &serde_json::json!({"questionId": question_id, "answers": answers}),
                    )
                    .await
            }
        }
    }

    pub(in super::super) async fn resolve_plan(
        &self,
        session_id: &str,
        plan_id: &str,
        approved: bool,
    ) -> Result<(), String> {
        self.resolve_plan_with_context(session_id, plan_id, approved, false)
            .await
    }

    /// Answer a plan card; `clear_context` with `approved` is "approve and clear context".
    pub(in super::super) async fn resolve_plan_with_context(
        &self,
        session_id: &str,
        plan_id: &str,
        approved: bool,
        clear_context: bool,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => crate::api_sessions::approvals::resolve_plan(
                AxumState(host.state.clone()),
                AxumPath(session_id.to_owned()),
                HeaderMap::new(),
                AxumJson(crate::api::ResolvePlan {
                    plan_id: plan_id.to_owned(),
                    approved,
                    clear_context,
                }),
            )
            .await
            .map(|_| ())
            .map_err(|status| format!("resolve inline plan: HTTP {status}")),
            Self::Service(host) => {
                host.client
                    .respond_interaction(
                        session_id,
                        "/resolve-plan",
                        &serde_json::json!({"planId": plan_id, "approved": approved, "clearContext": clear_context}),
                    )
                    .await
            }
        }
    }

    pub(in super::super) async fn steer(&self, session_id: &str, text: &str) -> Result<(), String> {
        match self {
            Self::Inline(host) => crate::api_sessions::messages::steer_session(
                AxumState(host.state.clone()),
                AxumPath(session_id.to_owned()),
                HeaderMap::new(),
                AxumJson(serde_json::json!({"text": text})),
            )
            .await
            .map(|_| ())
            .map_err(|status| format!("steer inline session: HTTP {status}")),
            Self::Service(host) => host.client.steer(session_id, text).await,
        }
    }

    /// One read-only side question on the live session, answered on its request prefix with
    /// nothing written back (`/side`, `/btw`). Both hosts reach the same engine operation.
    pub(in super::super) async fn side_question(
        &self,
        session_id: &str,
        question: &str,
    ) -> Result<String, String> {
        match self {
            Self::Inline(host) => {
                crate::api_side_question::answer(&host.state, session_id, question.to_string())
                    .await
                    .map_err(|status| crate::api_side_question::refusal(status.as_u16()))
            }
            Self::Service(host) => host.client.side_question(session_id, question).await,
        }
    }

    pub(in super::super) async fn interrupt(&self, session_id: &str) -> Result<(), String> {
        match self {
            Self::Inline(host) => crate::api_sessions::lifecycle::interrupt_session(
                AxumState(host.state.clone()),
                AxumPath(session_id.to_string()),
                HeaderMap::new(),
            )
            .await
            .map(|_| ())
            .map_err(|status| format!("interrupt inline session: HTTP {status}")),
            Self::Service(host) => host.client.interrupt(session_id).await,
        }
    }

    /// Prior user prompts of the session, oldest first (rewind picker rows).
    /// InlineHost reads its in-process session; ServiceHost uses the daemon's
    /// `rewind/points` route. Both reach the same engine operation.
    pub(in super::super) async fn rewind_points(
        &self,
        session_id: &str,
    ) -> Result<Vec<crate::api_sessions::rewind::RewindPoint>, String> {
        match self {
            Self::Inline(host) => {
                crate::api_sessions::rewind::rewind_points(&host.state, session_id).await
            }
            Self::Service(host) => host.client.rewind_points(session_id).await,
        }
    }

    pub(in super::super) async fn rewind_to(
        &self,
        session_id: &str,
        point: &crate::api_sessions::rewind::RewindPoint,
        mode: crate::api_sessions::rewind::RewindMode,
    ) -> Result<crate::api_sessions::rewind::RewindReport, String> {
        match self {
            Self::Inline(host) => {
                crate::api_sessions::rewind::rewind_to_message(&host.state, session_id, point, mode)
                    .await
            }
            Self::Service(host) => host.client.rewind_to(session_id, point, mode).await,
        }
    }

    /// Re-apply the most recent undo. A refusal is its message.
    pub(in super::super) async fn redo_last_undo(
        &self,
        session_id: &str,
    ) -> Result<crate::api_sessions::rewind::RewindReport, String> {
        match self {
            Self::Inline(host) => {
                crate::api_sessions::rewind::redo_last_undo(&host.state, session_id)
                    .await
                    .map_err(|refusal| refusal.message())
            }
            Self::Service(host) => host.client.redo(session_id).await,
        }
    }

    pub(in super::super) async fn wait_for_quiescence(
        &self,
        session_id: &str,
    ) -> Result<(), String> {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let active = match self {
                    Self::Inline(host) => host
                        .state
                        .get_session(session_id)
                        .ok_or_else(|| "inline session disappeared before settlement".to_string())?
                        .live_turn_handle
                        .is_active(),
                    Self::Service(host) => host.client.turn_is_active(session_id).await?,
                };
                if !active {
                    return Ok(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| TURN_SETTLE_TIMEOUT_MESSAGE.to_string())?
    }

    /// The TUI's host: the daemon when one holds the lock, else in-process
    /// under the single-writer lock (cli-and-tui R42, storage 27).
    pub(in super::super) async fn select() -> Result<Self, String> {
        let raw = std::env::var(run_host_env()).ok();
        parse_run_host_mode(raw.as_deref())?;
        if service_host_explicitly_selected() {
            return Ok(Self::Service(ServiceHost::connect().await?));
        }
        hold_inline_writer_lock()?;
        Ok(Self::Inline(Box::new(InlineHost::shared().await?)))
    }

    /// A headless call's host (headless-cli.md section 2.6, R13): a live
    /// daemon when one answers, otherwise in-process under the daemon's
    /// single-instance lock. No environment switch picks the route, and a
    /// headless call never starts a daemon.
    pub(in super::super) async fn select_for_call() -> Result<Self, String> {
        if let Some((base_url, token)) = resolve_daemon() {
            return Ok(Self::Service(
                ServiceHost::with_daemon(base_url, token).await,
            ));
        }
        if let Some((base_url, token)) = wait_for_inline_writer_lock_or_daemon().await? {
            return Ok(Self::Service(
                ServiceHost::with_daemon(base_url, token).await,
            ));
        }
        Ok(Self::Inline(Box::new(InlineHost::shared().await?)))
    }

    /// R26 (CodeRight RL15 rule 13): who hosts Membrane's resident, for the surfaces that show
    /// the context state. `None` when this host's `membrane_resident_host` option is off: those
    /// surfaces then say nothing, as before. Under a daemon this is what the daemon reported at
    /// connect; inline it is what this process can see now.
    pub(in super::super) fn context_host(&self) -> Option<String> {
        if !crate::host_options::membrane_resident_host() {
            return None;
        }
        match self {
            Self::Inline(_) => crate::membrane_binding::resident_host::host_for_display(),
            Self::Service(host) => host.context_host.clone(),
        }
    }

    /// As [`Self::context_host`], read again: a daemon starts hosting at the first Membrane use,
    /// which is after a run connected.
    pub(in super::super) async fn refresh_context_host(&self) -> Option<String> {
        if !crate::host_options::membrane_resident_host() {
            return None;
        }
        match self {
            Self::Inline(_) => crate::membrane_binding::resident_host::host_for_display(),
            Self::Service(host) => host
                .client
                .context_host()
                .await
                .or_else(|| host.context_host.clone()),
        }
    }

    /// Why Membrane context is off for this host, when turns run degraded.
    pub(in super::super) fn context_degraded_reason(&self) -> Option<String> {
        match self {
            Self::Inline(host) => host.state.context_degraded_reason().map(str::to_string),
            Self::Service(host) => host.context_degraded_reason.clone(),
        }
    }

    pub(in super::super) fn label(&self) -> &'static str {
        match self {
            Self::Inline(_) => "inline",
            Self::Service(_) => "service",
        }
    }

    pub(in super::super) async fn ensure_session(
        &self,
        args: &RunArgs,
        session_id: &str,
        workspace_root: &str,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => {
                host.ensure_session(args, session_id, workspace_root)
                    .await?;
            }
            Self::Service(host) => {
                host.client
                    .ensure_session(
                        session_id,
                        daemon_session_create_body(args, session_id, workspace_root),
                    )
                    .await?;
            }
        }
        // #476 (W5D-1): a session that already existed (a 409 on create, or an
        // evicted session resumed from storage) keeps its stored route, and a
        // session created without a model has none, so its turn never reaches a
        // provider. When the caller names a model and the session has none,
        // apply the caller's route. A session that has a model keeps it here; a headless
        // run that names another switches it (`apply_named_route`).
        if let Some(model) = args
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
        {
            let has_model = self
                .session_snapshot(session_id)
                .await?
                .and_then(|row| {
                    row.get("model")
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
                .is_some_and(|current| !current.trim().is_empty());
            if !has_model {
                self.patch_route(
                    session_id,
                    model,
                    args.provider
                        .as_deref()
                        .map(str::trim)
                        .filter(|p| !p.is_empty()),
                    args.effort
                        .as_deref()
                        .map(str::trim)
                        .filter(|e| !e.is_empty()),
                )
                .await?;
            }
        }
        // A session that already existed keeps the mode it was created with
        // unless the caller carries an explicit live mode (`/yolo`,
        // Shift+Tab); the engine adopts it at the start of this turn. Safe
        // mode is never relaxed.
        if let (false, Some(mode)) = (args.safe_mode, args.permission_mode) {
            self.apply_permission_mode(session_id, mode, args.trust_workspace)
                .await?;
        }
        Ok(())
    }

    /// Push the live permission mode onto an existing session. Inline goes
    /// through the same in-process path as the `permission-mode` route
    /// (including descendant tightening); Service posts to that route.
    pub(in super::super) async fn apply_permission_mode(
        &self,
        session_id: &str,
        mode: rightkit_agent_policy::PermissionMode,
        granted: bool,
    ) -> Result<(), String> {
        match self {
            Self::Inline(host) => {
                if let Some(live) = host.state.get_session(session_id) {
                    crate::api_permissions::apply_live_permission_mode(
                        &host.state,
                        &live,
                        mode,
                        granted,
                    )?;
                }
                Ok(())
            }
            Self::Service(host) => {
                host.client
                    .respond_interaction(
                        session_id,
                        "/permission-mode",
                        &serde_json::json!({ "mode": mode.wire_name(), "trustWorkspace": granted }),
                    )
                    .await
            }
        }
    }

    pub(in super::super) async fn submit_message(
        &self,
        session_id: &str,
        prompt: &str,
        workspace_root: &str,
    ) -> Result<i64, String> {
        self.submit_message_with_attachments(session_id, prompt, workspace_root, None, None)
            .await
    }

    pub(in super::super) async fn submit_message_with_attachments(
        &self,
        session_id: &str,
        prompt: &str,
        workspace_root: &str,
        attachments: Option<Vec<api::Attachment>>,
        sandbox_grant_prompts: Option<bool>,
    ) -> Result<i64, String> {
        self.submit_message_with_nonce(
            session_id,
            prompt,
            workspace_root,
            attachments,
            sandbox_grant_prompts,
            None,
        )
        .await
    }

    pub(in super::super) async fn submit_message_with_nonce(
        &self,
        session_id: &str,
        prompt: &str,
        workspace_root: &str,
        attachments: Option<Vec<api::Attachment>>,
        sandbox_grant_prompts: Option<bool>,
        nonce: Option<&str>,
    ) -> Result<i64, String> {
        match self {
            Self::Inline(host) => {
                host.submit_message_with_nonce(
                    session_id,
                    prompt,
                    workspace_root,
                    attachments,
                    sandbox_grant_prompts,
                    nonce,
                )
                .await
            }
            Self::Service(host) => {
                host.client
                    .submit_message_with_nonce(
                        session_id,
                        prompt,
                        workspace_root,
                        attachments,
                        sandbox_grant_prompts,
                        nonce,
                    )
                    .await
            }
        }
    }

    pub(in super::super) async fn open_event_stream(
        &self,
        session_id: &str,
        after: i64,
        human: bool,
    ) -> Result<SessionEventStream, String> {
        match self {
            Self::Inline(host) => host
                .open_event_stream(session_id, after, human)
                .await
                .map(SessionEventStream::Inline),
            Self::Service(host) => host
                .client
                .open_event_stream(session_id, after)
                .await
                .map(SessionEventStream::Service),
        }
    }

    pub(in super::super) async fn events_after(
        &self,
        session_id: &str,
        after: i64,
    ) -> Result<Vec<serde_json::Value>, String> {
        match self {
            Self::Inline(host) => host.events_after(session_id, after).await,
            Self::Service(host) => host.client.events_after(session_id, after).await,
        }
    }

    /// One bounded older-history page (`seq < before_seq`, ascending, at
    /// most `limit` events) for transcript scrollback. InlineHost serves it
    /// from its composed state's durable store; ServiceHost uses the same
    /// `?before&limit` history endpoint through the existing client
    /// transport. Paging never requires an active turn and never triggers
    /// daemon discovery on the InlineHost path.
    pub(in super::super) async fn fetch_history(
        &self,
        session_id: &str,
        before_seq: i64,
        limit: usize,
    ) -> Result<serde_json::Value, String> {
        match self {
            Self::Inline(host) => host.fetch_history(session_id, before_seq, limit).await,
            Self::Service(host) => host
                .client
                .events_before(session_id, before_seq, Some(limit))
                .await
                .map(serde_json::Value::Array),
        }
    }

    /// Execute a slash command through the host's own command surface.
    /// InlineHost runs the shared in-process dispatch on its composed
    /// state; ServiceHost keeps the existing `/commands/execute` client
    /// transport. Both return the canonical `CommandResult` JSON
    /// (`success`, `output`, `action`).
    pub(in super::super) async fn execute_command(
        &self,
        input: &str,
        session_id: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        self.execute_command_in(input, session_id, None).await
    }

    /// [`Self::execute_command`] with the caller's workspace, which a plugin
    /// command uses when the session is not stored yet.
    pub(in super::super) async fn execute_command_in(
        &self,
        input: &str,
        session_id: Option<&str>,
        workspace_root: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        match self {
            Self::Inline(host) => {
                host.execute_command(input, session_id, workspace_root)
                    .await
            }
            Self::Service(host) => {
                host.client
                    .execute_slash_in(input, session_id, workspace_root)
                    .await
            }
        }
    }
}

pub(in super::super) enum SessionEventStream {
    Inline(InlineEventStream),
    Service(DaemonEventStream),
}

impl SessionEventStream {
    pub(in super::super) async fn next_event(
        &mut self,
    ) -> Result<Option<serde_json::Value>, String> {
        match self {
            Self::Inline(stream) => stream.next_event().await,
            Self::Service(stream) => stream.next_event().await,
        }
    }
}

pub(in super::super) struct InlineEventStream {
    pub(in super::super) live: Arc<api::LiveSession>,
    pub(in super::super) subscription: ConduitSubscription,
    pub(in super::super) pending: VecDeque<ProtocolEvent>,
    pub(in super::super) last_delivered_seq: i64,
}

impl InlineEventStream {
    pub(in super::super) async fn next_event(
        &mut self,
    ) -> Result<Option<serde_json::Value>, String> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                if !matches!(event, ProtocolEvent::StreamResyncRequired { .. }) {
                    self.last_delivered_seq = self.last_delivered_seq.max(seq_of(&event));
                }
                return serde_json::to_value(event)
                    .map(Some)
                    .map_err(|error| format!("encode inline event: {error}"));
            }

            match self.subscription.recv().await {
                ConduitReceive::Event(event) => {
                    let seq = seq_of(&event);
                    // Live projections ride the anchor of the newest durable
                    // seq and never advance or dedup against the durable cursor.
                    if event.is_durable_fact() {
                        if seq <= self.last_delivered_seq {
                            continue;
                        }
                        self.last_delivered_seq = seq;
                    }
                    return serde_json::to_value(event)
                        .map(Some)
                        .map_err(|error| format!("encode inline event: {error}"));
                }
                ConduitReceive::Lagged { .. } => {
                    let event = match self.live.conduit.replay_after(self.last_delivered_seq) {
                        ConduitReplay::ResyncRequired {
                            after_seq,
                            oldest_available_seq,
                            high_water_mark,
                        } => inline_resync_event(
                            &self.live.id,
                            after_seq,
                            oldest_available_seq,
                            high_water_mark,
                        ),
                        ConduitReplay::Events(events) => {
                            let high_water_mark = self.live.conduit.current_high_water();
                            let oldest_available_seq = events
                                .first()
                                .map(seq_of)
                                .unwrap_or_else(|| high_water_mark.saturating_add(1));
                            inline_resync_event(
                                &self.live.id,
                                self.last_delivered_seq,
                                oldest_available_seq,
                                high_water_mark,
                            )
                        }
                    };
                    return serde_json::to_value(event)
                        .map(Some)
                        .map_err(|error| format!("encode inline resync event: {error}"));
                }
                ConduitReceive::Closed => return Ok(None),
            }
        }
    }
}

pub(in super::super) fn inline_resync_event(
    session_id: &str,
    after_seq: i64,
    oldest_available_seq: i64,
    high_water_mark: i64,
) -> ProtocolEvent {
    ProtocolEvent::StreamResyncRequired {
        session_id: session_id.to_string(),
        seq: high_water_mark.saturating_add(1),
        created_at: now_iso(),
        after_seq,
        oldest_available_seq,
        high_water_mark,
    }
}
