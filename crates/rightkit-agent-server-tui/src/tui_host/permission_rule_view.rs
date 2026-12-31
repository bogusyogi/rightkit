use super::*;

/// The seam onto whatever actually runs a turn.
///
/// Implemented once, in `main_runtime_interactive_session.rs`, where
/// `RunArgs`/`run_session`/`SessionTurnModel` are already in scope. This
/// trait is the only thing this module knows about the engine. Methods take
/// `&self`: an implementation owns its mutable session state (turn-boundary
/// model switches, provider id) behind its own interior mutability (e.g.
/// `Arc<Mutex<SessionTurnModel>>`), which is what lets [`Self::spawn_turn`]
/// return a real `'static` task instead of a future borrowed from `&mut
/// self` that this loop would have to poll without ever yielding back to the
/// input thread.
/// One permission rule as the REST API reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRuleView {
    pub pattern: String,
    pub effect: String,
}

/// True when a deny rule already blocks this request, so "always allow"
/// must not be offered or installed for it.
pub(super) fn request_denied_by_rules(kind: &ApprovalKind, rules: &[PermissionRuleView]) -> bool {
    let target = match kind {
        ApprovalKind::Exec { command, .. } => {
            rightkit_agent_policy::ToolRuleTarget::new("shell").with_command(command.trim())
        }
        ApprovalKind::Patch { changes, .. } => {
            let mut target = rightkit_agent_policy::ToolRuleTarget::new("edit_file");
            if let Some(path) = changes.keys().next() {
                target = target.with_path(path.display().to_string());
            }
            target
        }
        ApprovalKind::Generic { .. } => return false,
    };
    rules
        .iter()
        .filter(|rule| rule.effect.eq_ignore_ascii_case("deny"))
        .any(|rule| {
            rightkit_agent_policy::Rule::new(
                rule.pattern.clone(),
                rightkit_agent_policy::PermissionDecision::Deny,
                rightkit_agent_policy::RuleSource::Session,
            )
            .matches_target(&target)
        })
}

/// Install the exact rule the card showed. Re-reads the rules first: a deny
/// that appeared since the card was drawn, or rules that cannot be read,
/// stop the install. Patterns are installed in order; the first rejection
/// (the routes validate) aborts.
pub(super) async fn install_allow_rule(
    host: &impl TurnHost,
    entry: Option<(
        rightkit_terminal_ui::render::allow_rule::AllowRule,
        ApprovalKind,
    )>,
    session_id: &str,
) -> Result<(), String> {
    let (rule, kind) = entry.ok_or("no rule was offered for this request")?;
    let rules = host.permission_rules(session_id).await?;
    if request_denied_by_rules(&kind, &rules) {
        return Err("a deny rule blocks this request".into());
    }
    let root = host
        .active_directory()
        .map(|dir| dir.strip_prefix(r"\\?\").unwrap_or(&dir).to_string())
        .ok_or("no workspace to scope the rule to")?;
    for pattern in &rule.patterns {
        host.install_permission_rule(session_id, pattern, &root)
            .await?;
    }
    Ok(())
}

pub(super) async fn refresh_deny_rules(
    host: &impl TurnHost,
    session: &mut SessionState,
    events: &[DaemonEvent],
) {
    if events
        .iter()
        .any(|event| matches!(event, DaemonEvent::ToolApprovalRequested { .. }))
    {
        session.deny_rules = host.permission_rules(&session.active_session).await.ok();
    }
}

pub trait TurnHost: Send + Sync + 'static {
    /// Snapshot active shells and tasks owned by current execution host.
    fn running_work(
        &self,
        _session_id: &str,
    ) -> impl std::future::Future<Output = Vec<rightkit_terminal_ui::bots_panel::RunningProjection>>
    {
        async move { Vec::new() }
    }

    /// Live plugin UI slots (A201-1): the declared status, band and toast slots of enabled plugins.
    fn plugin_ui_slots(
        &self,
    ) -> impl std::future::Future<Output = Vec<crate::tui_plugin_slots::SlotSpec>> {
        async move { Vec::new() }
    }

    /// The text one slot's command produced, or None.
    fn plugin_slot_output(
        &self,
        _slot_id: &str,
    ) -> impl std::future::Future<Output = Option<String>> {
        async move { None }
    }

    fn stop_running_work(
        &self,
        _session_id: &str,
        _kind: &str,
        _id: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Running work control is unavailable for this host".into()) }
    }

    fn running_output(
        &self,
        _id: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Live shell output is unavailable for this host".into()) }
    }

    /// A070: take the input lease of a live interactive PTY process.
    fn pty_attach(
        &self,
        _id: &str,
    ) -> impl std::future::Future<Output = Result<rightkit_terminal_ui::pty_attach::PtyLease, String>>
    {
        async move { Err("Interactive PTY attach is unavailable for this host".into()) }
    }

    /// A070: lease-fenced stdin write to an attached PTY process.
    fn pty_write(
        &self,
        _id: &str,
        _bytes: &[u8],
        _epoch: u64,
        _sequence: u64,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Interactive PTY input is unavailable for this host".into()) }
    }

    fn pty_resize(
        &self,
        _id: &str,
        _rows: u16,
        _cols: u16,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Interactive PTY resize is unavailable for this host".into()) }
    }

    fn pty_detach(&self, _id: &str) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Interactive PTY detach is unavailable for this host".into()) }
    }

    /// Start a new turn for `prompt` as its own task and return a handle to
    /// it. The handle's output is the process exit code `run_session` would
    /// have returned.
    fn spawn_turn(&self, prompt: String) -> JoinHandle<i32>;

    /// D16: start a turn addressed to one child agent, never the root route.
    fn spawn_agent_turn(
        &self,
        _agent_id: &AgentId,
        _prompt: String,
    ) -> Result<JoinHandle<i32>, String> {
        Err("Direct child-agent chat is unavailable for this host".into())
    }

    /// P5/P6: mutate or export a selected session through canonical session APIs.
    fn session_action(
        &self,
        _action: &str,
        _session_id: &str,
        _value: Option<&str>,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Session action is unavailable for this host".into()) }
    }

    fn worktree_action(
        &self,
        _action: &str,
        _args: &[&str],
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Worktree operations are unavailable for this host".into()) }
    }

    /// P6: retrieve session insight projection from Adapt.
    fn insights(&self) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Session insights are unavailable for this host".into()) }
    }

    /// Settle execution before the presentation handle is discarded. A failed
    /// acknowledgement must leave replacement work unstarted.
    fn cancel_turn(&self) -> impl std::future::Future<Output = Result<(), String>>;

    /// Deliver `text` to the running turn now (Tab push). Hosts without a
    /// mid-turn delivery seam return `Err`, and the caller queues instead.
    fn steer_turn(&self, _text: &str) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("this host cannot steer a running turn".to_string()) }
    }

    fn resolve_approval(
        &self,
        _session_id: &str,
        _tool_call_id: &str,
        _decision: rightkit_agent_engine_protocol::ReviewDecision,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Approval controls are unavailable for this host".into()) }
    }

    /// Session and persistent permission rules visible to `session_id`
    /// (`GET /sessions/{id}/permission-rules` + `GET /permission-rules`).
    /// `Err` makes the approval card withhold "always allow": a deny that
    /// cannot be read is treated as present.
    fn permission_rules(
        &self,
        _session_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<PermissionRuleView>, String>> {
        async move { Err("Permission rules are unavailable for this host".into()) }
    }

    /// Install one allow rule for `session_id` (now, via the session-rule
    /// route) and for `workspace_root` (durably, via the project-scope
    /// persistent-rule route). Both routes validate the pattern first.
    fn install_permission_rule(
        &self,
        _session_id: &str,
        _pattern: &str,
        _workspace_root: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Permission rules are unavailable for this host".into()) }
    }

    fn answer_question(
        &self,
        _question_id: &str,
        _answers: serde_json::Value,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Question responses are unavailable for this host".into()) }
    }

    fn resolve_credential_request(
        &self,
        _session_id: &str,
        _request_id: &str,
        _action: &str,
        _secret: Option<&str>,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Credential recovery is unavailable for this host".into()) }
    }

    fn resolve_mcp_elicitation(
        &self,
        _session_id: &str,
        _request_id: &str,
        _action: rightkit_agent_engine_protocol::ElicitationAction,
        _content: Option<serde_json::Value>,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("MCP elicitation is unavailable for this host".into()) }
    }

    fn resolve_plan(
        &self,
        _plan_id: &str,
        _approved: bool,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Plan responses are unavailable for this host".into()) }
    }

    /// Answer the plan card; `clear_context` with `approved` is "approve and clear context".
    /// A host without the third choice refuses it rather than approving without clearing.
    fn resolve_plan_with_context(
        &self,
        plan_id: &str,
        approved: bool,
        clear_context: bool,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move {
            if clear_context {
                return Err("Clearing the context on approval is unavailable for this host".into());
            }
            self.resolve_plan(plan_id, approved).await
        }
    }

    /// The TUI is quitting with cards still open (cli-and-tui R10): decline
    /// each approval, question and plan with the reason `detached`, so the
    /// turn reports `detached`, never "denied by user".
    fn decline_open_interactions_as_detached(
        &self,
        _approval_ids: Vec<(String, String)>,
        _question_ids: Vec<String>,
        _plan_ids: Vec<String>,
    ) -> impl std::future::Future<Output = ()> {
        async move {}
    }

    /// Resolve typed input (with or without a leading `/`) to a command's
    /// canonical name, via the one shared registry
    /// (`crate::cli::command_registry::CommandRouter`). `None` means the
    /// text is not a command at all -- an ordinary prompt or interjection.
    fn resolve_command(&self, input: &str) -> Option<String>;

    /// Gate a resolved command name. `mid_turn` is true exactly when a turn
    /// is currently in flight. This is the real, non-test call site for
    /// `crate::cli::command_registry::enforce_mid_turn`: a bare, strictly
    /// sequential REPL has no moment where a command and a running turn
    /// coexist to gate between; this concurrent loop is that moment.
    fn check_command(&self, name: &str, mid_turn: bool) -> Result<(), String>;

    /// Execute an already-resolved, already-gated command. `rest` is
    /// whatever followed the command word, already trimmed. Returns `true`
    /// if the host should exit after this call. Async because the host may
    /// delegate the command to the daemon slash surface (P1-1), which is an
    /// HTTP round trip.
    fn execute_command(&self, name: &str, rest: &str) -> impl std::future::Future<Output = bool>;

    /// Give the host a handle to the TUI input reader's exclusive-pause
    /// handshake. When a host surface needs exclusive use of the tty (e.g.
    /// `/onboard`'s line-based prompts, which must not race the TUI's
    /// crossterm reader), it calls [`InputPause::request`], which completes
    /// only AFTER the reader has exited `poll`/`read` and acknowledged it
    /// will not touch the tty again until resume. Default no-op for hosts
    /// that own no TUI input thread.
    fn attach_input_pause(&self, _pause: Arc<InputPause>) {}

    /// Whether the host is currently holding TUI input paused (requested or
    /// reader-acknowledged). `drive` uses this to drop events racing the
    /// pause window, so stale keystrokes are never replayed into the
    /// composer while a blocking surface owns the tty.
    fn input_paused(&self) -> bool {
        false
    }

    /// One-shot "a blocking command consumed the tty and queued events must be
    /// dropped". `drive` calls this AFTER a command returns (the loop cannot
    /// drain while the command blocks it), and discards everything queued in
    /// the input channel when it returns `true`. The host sets it when it
    /// pauses input; the drive loop clears it by reading it.
    fn take_input_drain(&self) -> bool {
        false
    }

    /// Feed [`NavView`] from the host's live session/agent state. This is the
    /// daemon feed seam (P1-5): a daemon-backed host lists real sessions and
    /// agent trees here; the default feeds the honest local stub (one session,
    /// one agent — the state a host with no daemon connection actually has).
    /// Called whenever a picker is about to open, so running/done state always
    /// reflects what is true right now.
    fn refresh_nav(
        &self,
        nav: &mut NavView,
        turn_in_flight: bool,
    ) -> impl std::future::Future<Output = ()> {
        async move {
            refresh_nav(nav, turn_in_flight, "-");
        }
    }

    /// Scoped stop of a remote agent (an id this host does not own a local
    /// turn for), covering the exact subtree scope. A daemon-backed host
    /// interrupts each daemon session in the scope (the daemon recursively
    /// cancels a sub-session's descendants), stopping exactly that subtree —
    /// never its parent or siblings. The default refuses: no daemon feed
    /// means remote agents cannot be reached, and a refusal is never widened
    /// into "stop everything".
    /// #140: deliver a follow-up message to a running subagent (its own
    /// daemon session) over the live steer channel `followup_subagent` uses.
    fn message_remote_agent(
        &self,
        _agent: &AgentId,
        _text: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("Cannot message a remote agent: no daemon feed is connected.".to_string()) }
    }

    fn stop_remote_subtree(
        &self,
        _scope: &[AgentId],
    ) -> impl std::future::Future<Output = Result<usize, String>> {
        async move {
            Err(
                "Cannot stop a remote agent: no daemon feed is connected. Nothing was stopped."
                    .to_string(),
            )
        }
    }

    /// Re-point this host at another root session (P1-5 sideways movement).
    /// The default refuses: a single-session host has nothing to switch to.
    fn switch_session(
        &self,
        id: &SessionId,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move {
            Err(format!(
                "Cannot switch to session {id}: no daemon feed is connected."
            ))
        }
    }

    /// Create a brand-new root session and return its id (S:I5's `/new`).
    /// The default refuses: creating a daemon session needs the daemon
    /// feed, and refusing is honest -- `/new` then reports that nothing was
    /// started instead of clearing the view and calling it a new session.
    /// A daemon-backed host overrides this; see the lane report.
    fn new_session(&self) -> impl std::future::Future<Output = Result<SessionId, String>> {
        async move {
            Err(
            "Cannot start a new session: no daemon feed is connected, so only this session exists."
                .to_string(),
        )
        }
    }

    /// `--plain` exactly as the CLI parsed it (S:I7). Defaults to "not
    /// requested": a host that does not carry the flag still resolves
    /// reduced motion from the environment.
    fn plain_output(&self) -> bool {
        false
    }

    /// `--reduced-motion` exactly as the CLI parsed it (S:I7). Same default
    /// reasoning as [`Self::plain_output`].
    fn reduced_motion(&self) -> bool {
        false
    }

    /// The live session permission mode (`/ask`, `/accept-edits`, `/auto`,
    /// `/yolo`, Shift+Tab). Hosts that own no permission state report `Ask`.
    fn permission_mode(&self) -> rightkit_agent_policy::PermissionMode {
        rightkit_agent_policy::PermissionMode::Ask
    }

    fn permission_warning(&self) -> Option<&'static str> {
        None
    }

    /// Switch the live permission mode; the engine adopts it at the start of
    /// the next turn. Default no-op for hosts with no permission state.
    fn set_permission_mode(&self, _mode: rightkit_agent_policy::PermissionMode) {}

    /// Fetch a remote agent's recent transcript for read-only viewing on
    /// Descend. A daemon-backed host returns a bounded, rendered excerpt AND
    /// records the last-seen event sequence for this agent as the starting
    /// cursor; the default (no feed) returns `None`, so the host says so
    /// honestly.
    fn fetch_agent_transcript(
        &self,
        _id: &AgentId,
    ) -> impl std::future::Future<Output = Option<String>> {
        async move { None }
    }

    /// Poll for NEW events of a viewed agent after the host's last-seen
    /// cursor (P1-5 live agent transcript). Returns display-ready lines for
    /// events newer than that cursor (bounded to a newest window) and
    /// advances the cursor; `None` means nothing new. The default (no feed)
    /// never yields anything. Called on the maintenance tick while an agent
    /// view is open — polling never pauses or owns the viewed worker.
    fn poll_agent_transcript(
        &self,
        _id: &AgentId,
    ) -> impl std::future::Future<Output = Option<Vec<String>>> {
        async move { None }
    }

    /// Poll typed events for active session after host-owned cursor. This is
    /// deliberately separate from agent transcript projection: daemon event
    /// families retain their semantic shape through S:I3's reducer instead
    /// of being flattened into assistant text before the TUI sees them.
    fn poll_timeline_events(&self) -> impl std::future::Future<Output = Vec<DaemonEvent>> {
        async move { Vec::new() }
    }

    /// Sessions whose message text matches `query`, as `(session id, title, snippet)`, best first. The resume
    /// picker lists them beside its title matches. The default has no store to search.
    fn search_session_content(
        &self,
        _query: &str,
    ) -> impl std::future::Future<Output = Vec<(String, String, String)>> {
        async move { Vec::new() }
    }

    /// Whether a producer other than the in-flight turn can emit timeline
    /// events right now — i.e. an already-connected daemon feed under
    /// ServiceHost. Must never resolve or autostart a connection to answer:
    /// the default is `false`, so an inline host's idle loop does not poll a
    /// feed that cannot produce, and a disconnected service feed cannot
    /// spawn a daemon just to watch for events.
    fn external_feed_available(&self) -> bool {
        false
    }

    /// Page one bounded batch of the ACTIVE session's older durable history
    /// from the daemon's SQLite ledger (P2-5). `before_seq` is an exclusive
    /// cursor; `limit` bounds the page. Entries are oldest-first with their
    /// sequence numbers so the caller can advance its cursor. The default
    /// refuses: no feed means there is no ledger to page from.
    /// After `switch_session`: where the replay of the session switched to begins (the oldest seq it
    /// replays, and whether nothing older is stored), so the transcript reader pages older history from
    /// there. `None` when the whole history replays.
    fn take_resume_floor(&self) -> Option<(i64, bool)> {
        None
    }

    fn fetch_older_history_page(
        &self,
        _before_seq: i64,
        _limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<HistoryPageEntry>, String>> {
        async move { Err("no daemon feed is connected; older history cannot be paged".to_string()) }
    }

    /// Truthful startup/context readiness (KRN defect #4). A host backed by
    /// a lazily-initialized context worker (InlineHost/Membrane) publishes
    /// its real state here so `drive` can post a concise notice instead of
    /// implying readiness the host does not have; typing, redraw, cancel,
    /// and exit stay responsive regardless of what this reports. The
    /// default is `None`: a host with no such background lifecycle (e.g.
    /// an already-connected ServiceHost) has nothing to report.
    fn readiness(&self) -> Option<tokio::sync::watch::Receiver<HostReadiness>> {
        None
    }

    /// The shared model catalog as [`ModelChoice`] rows for the model/effort
    /// picker (Stage 3). Async because a truthful catalog resolves live
    /// broker auth status (subscription account model lists) rather than a
    /// stale sync snapshot. Rows must mark `is_current`/`is_default` from the
    /// *committed* route (`SessionRuntimeOptions`), not a pending draft —
    /// the picker only displays. The default is an empty catalog: a host
    /// with no route authority opens the picker over nothing instead of
    /// fabricating entries.
    fn model_catalog(
        &self,
    ) -> impl std::future::Future<Output = Vec<rightkit_terminal_ui::nav::ModelChoice>> {
        async move { Vec::new() }
    }

    /// The committed route: the model/effort the session's next admitted
    /// turn will actually use. Drives the identity strip's effort field and
    /// picker `(current)` marking. `None` fields mean "not known" — they are
    /// never guessed here.
    fn committed_route(&self) -> CommittedRoute {
        CommittedRoute::default()
    }

    /// A requested-but-not-yet-committed route selection, rendered by the
    /// identity strip as `→ model·effort` until the authority settles it.
    /// `None` when nothing is pending.
    fn pending_route_label(&self) -> Option<String> {
        None
    }

    /// Apply a model selection through the existing route authority
    /// (`model_route`/`inference_selection`), exactly as `/model` would.
    /// The picker emits ids from [`Self::model_catalog`] verbatim; unknown
    /// or unavailable ids must error here, never be clamped to another
    /// model. The default refuses: no route authority means no selection.
    fn select_model(
        &self,
        _model_id: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("model selection is unavailable for this host".to_string()) }
    }

    /// Apply an effort selection through the same route authority, exactly
    /// as `/effort` would. Same refusal semantics as [`Self::select_model`].
    fn select_effort(
        &self,
        _effort_id: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("effort selection is unavailable for this host".to_string()) }
    }

    /// Commit one validated model/effort pair through one route update.
    fn select_route(
        &self,
        _model_id: &str,
        _effort_id: Option<&str>,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("route selection is unavailable for this host".into()) }
    }

    /// The provider-grouped catalog for the provider-first `/model` picker
    /// and the `/providers` visibility manager: configured providers with
    /// their catalog rows (visibility flags included) for `/model`, plus
    /// every other known provider for `/providers`. Same build as
    /// [`Self::model_catalog`], grouped differently. Empty means the host
    /// has no route authority — the pickers notice instead of fabricating.
    fn provider_catalog(
        &self,
    ) -> impl std::future::Future<Output = Vec<rightkit_terminal_ui::nav::ProviderChoice>> {
        async move { Vec::new() }
    }

    /// Persist one model's `/model` visibility for a provider (`/providers`
    /// Space toggle). `model` is the real catalog model id; `hidden` is the
    /// NEW state. Errors surface as transcript notices.
    fn set_model_visibility(
        &self,
        _provider: &str,
        _model: &str,
        _hidden: bool,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Ok(()) }
    }

    /// Run one `/providers` level-2 action (sign in/out, add/replace/remove
    /// key, test connection, status) and return the message line to show.
    /// `secret` is the typed API key for add/replace only.
    fn provider_action(
        &self,
        _provider: &str,
        _action: rightkit_terminal_ui::nav::ProviderAction,
        _secret: Option<rightkit_terminal_ui::nav::SecretText>,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("provider actions are unavailable for this host".to_string()) }
    }

    /// Canonical root & display label for each enrolled repository choice.
    fn repository_catalog(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn select_repository(
        &self,
        _root: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("repository selection is unavailable for this host".into()) }
    }

    /// The active tool/admission scope, which may differ from the launch cwd.
    fn active_directory(&self) -> Option<String> {
        std::env::current_dir()
            .ok()
            .map(|root| root.display().to_string())
    }

    /// Answer one `@` file-search query from the host's canonical file
    /// source — the same gitignore-aware workspace discovery `list_files`
    /// runs (`rightkit_agent_coding_tools::list_files::discover_workspace_files`),
    /// scoped to the selected repository root, never a TUI-local scanner.
    /// The drive loop hands the composer's latest request here verbatim and
    /// handles empty/cancel itself, so `query` is always non-empty.
    /// Implementations must bound the work (a capped, off-executor walk);
    /// the drive loop cannot stall input on discovery. The default yields
    /// no matches: a host with no selected repository has no canonical
    /// scope to search and must not fabricate a listing.
    fn file_search(
        &self,
        _query: &str,
    ) -> impl std::future::Future<Output = Vec<rightkit_terminal_ui::composer::FileMatch>> {
        async move { Vec::new() }
    }

    /// One-shot: a command surface (`/model`, `/effort`) asked the host to
    /// open a route picker. The command adapter owns the request queue; this
    /// host only consumes it. Default `None`: nothing requests a picker.
    fn take_picker_request(&self) -> Option<PickerRequest> {
        None
    }

    /// R41: the next queued startup gate (provider screen, model picker,
    /// Home), if any. The drive loop asks only while no picker is open, so
    /// the gates that lose the first slot follow it one by one and none is
    /// dropped silently. Priority: providers, then model, then Home.
    fn take_startup_picker(&self) -> Option<PickerRequest> {
        None
    }

    /// D3 rewind: this session's prior user prompts, oldest first. Default
    /// refuses: a host without a session ledger has nothing to rewind.
    fn rewind_points(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<crate::api_sessions::rewind::RewindPoint>, String>>
    {
        async move { Err("Rewind is not available from this host.".to_string()) }
    }

    /// D3 rewind: restore conversation and/or files to just before `point`.
    /// `/redo`: re-apply the most recent `/undo`. A refusal is its message.
    fn redo_last_undo(
        &self,
    ) -> impl std::future::Future<Output = Result<crate::api_sessions::rewind::RewindReport, String>>
    {
        async move { Err("Redo is not available from this host.".to_string()) }
    }

    fn rewind_to(
        &self,
        _point: &crate::api_sessions::rewind::RewindPoint,
        _mode: crate::api_sessions::rewind::RewindMode,
    ) -> impl std::future::Future<Output = Result<crate::api_sessions::rewind::RewindReport, String>>
    {
        async move { Err("Rewind is not available from this host.".to_string()) }
    }

    /// The home screen closed (a choice was made or Esc): hosts release
    /// any picker request they deferred behind it.
    fn home_closed(&self) {}

    /// D14/D15: every known project with its chats, across ALL projects.
    fn project_catalog(
        &self,
    ) -> impl std::future::Future<Output = Vec<crate::tui_projects::ProjectEntry>> {
        async move { Vec::new() }
    }

    /// The session id the host's next turn targets, when it owns one.
    fn current_session(&self) -> Option<String> {
        None
    }

    /// D5: resolved `[tui]` preferences.
    fn tui_settings(&self) -> crate::tui_projects::TuiSettings {
        crate::tui_projects::TuiSettings::default()
    }

    /// D5: persist one `[tui]` setting (`theme`, `notify`, `vim`,
    /// `statusline`) and return a confirmation line.
    fn set_tui_setting(
        &self,
        _key: &str,
        _value: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("settings are unavailable for this host".into()) }
    }

    /// Every model of every provider that is ready: provider, model, on. What `model list --all`
    /// prints.
    fn model_rows(&self) -> impl std::future::Future<Output = Vec<(String, String, bool)>> {
        async move { Vec::new() }
    }

    /// Keep a model as the default, and use it now.
    fn keep_default_model(
        &self,
        _provider: &str,
        _model: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("settings are unavailable for this host".into()) }
    }

    /// The rows of `/config` above the look of the terminal: text and what Enter does.
    fn settings_rows(
        &self,
    ) -> impl std::future::Future<Output = Vec<(String, crate::tui_projects::PickAction)>> {
        async move { Vec::new() }
    }

    /// Write one key of the settings file (or take it out) and apply it to this chat.
    fn apply_setting(
        &self,
        _key: &str,
        _value: Option<&str>,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("settings are unavailable for this host".into()) }
    }

    /// Turn one model off or on again, as `model disable` / `enable` do.
    fn switch_model(
        &self,
        _provider: &str,
        _model: &str,
        _off: bool,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("settings are unavailable for this host".into()) }
    }

    /// The end of the newest log file, or why there is none.
    fn log_tail(&self) -> String {
        "no log in this host".to_string()
    }

    /// Whether a new server may take this name.
    fn check_server_name(&self, _name: &str) -> Result<(), String> {
        Err("settings are unavailable for this host".into())
    }
    /// The models a server of one's own lists.
    fn server_models(
        &self,
        _draft: &crate::tui_projects::ServerDraft,
    ) -> impl std::future::Future<Output = Result<Vec<String>, String>> {
        async move { Err("settings are unavailable for this host".into()) }
    }
    /// Write a server of one's own into the settings file, as `provider add` does.
    fn add_server(
        &self,
        _draft: &crate::tui_projects::ServerDraft,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("settings are unavailable for this host".into()) }
    }
    /// Whether `/warm` is on for the chat in view.
    fn keeps_warm(&self) -> bool {
        false
    }

    /// D6: the footer chip for the active chat's goal, if one is open.
    fn goal_chip(&self) -> Option<String> {
        None
    }

    /// D6: read or mutate the active chat's canonical goal through the same
    /// session authority used by `/goal` in other surfaces. `op` is one of
    /// `get|set|edit|pause|resume|clear`; `text` is required for set/edit.
    /// Returns the API's goal snapshot so the host can refresh its footer
    /// projection without creating a TUI-owned goal store.
    fn goal_op(
        &self,
        _op: &str,
        _text: Option<&str>,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, String>> {
        async move { Err("goals are unavailable for this host".into()) }
    }

    /// D2: current policy for one canonical workspace root.
    fn workspace_trust(
        &self,
        _root: &str,
    ) -> impl std::future::Future<Output = Result<rightkit_agent_policy::WorkspaceTrust, String>>
    {
        async move { Err("workspace trust is unavailable for this host".into()) }
    }

    /// D2: persist an explicit user trust decision for one workspace root.
    fn trust_workspace(
        &self,
        _root: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> {
        async move { Err("workspace trust is unavailable for this host".into()) }
    }

    /// P3: canonical workspace diff text for read-only inspection. With
    /// `turn_only`, limited to the files the last turn changed.
    fn workspace_diff(
        &self,
        _turn_only: bool,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Workspace diff is unavailable for this host".into()) }
    }

    /// P15: bounded durable session event trace for native inspection.
    /// Every session row of this workspace (with `forkedFromSessionId`) for `/tree`.
    fn session_tree_rows(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<serde_json::Value>, String>> {
        async move { Err("session tree is not available from this host".to_string()) }
    }

    fn session_log(
        &self,
        _session_id: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Session event trace is unavailable for this host".into()) }
    }

    /// P15: redacted canonical hook readiness from `/hooks/status`.
    fn hooks_status(&self) -> impl std::future::Future<Output = Result<String, String>> {
        async move { Err("Hook readiness is unavailable for this host".into()) }
    }

    /// D18: reason displayed when context is unavailable and turns run
    /// visibly degraded. The readiness channel remains the startup source;
    /// this accessor keeps the reason visible after startup settles.
    fn context_degraded_reason(&self) -> Option<String> {
        None
    }

    /// R26 (rightkit#2104; CodeRight RL15 rule 13): who hosts Membrane's resident, for the
    /// footer: `pulse`, this host's own id, `other` or `none`. `None` when this host does not
    /// take part (its `membrane_resident_host` option is off), and the footer then says nothing.
    fn context_host(&self) -> Option<String> {
        None
    }

    /// D6: a prompt the host wants submitted as the next turn right after a
    /// command ran (`/goal set` starts working toward the goal).
    fn take_followup_prompt(&self) -> Option<String> {
        None
    }

    /// #132: expand a custom slash command (`/name args`) to the prompt it
    /// submits. `None` for anything that is not a custom command.
    fn custom_command_prompt(&self, _input: &str) -> Option<String> {
        None
    }

    /// A prompt the user typed that holds `!{cmd}` markers: stage it so the host expands the
    /// markers inside the turn it starts next (each command goes through the shell permission
    /// policy, and an `Ask` raises the usual approval card). `false` when there is nothing to expand.
    fn stage_inline_shell(&self, _text: &str) -> bool {
        false
    }

    /// Whether `text` is the prompt `stage_inline_shell` staged. Its echo waits for the expanded
    /// text the turn records, so the transcript holds one block for it.
    fn inline_shell_staged(&self, _text: &str) -> bool {
        false
    }
}

/// Which route picker a [`TurnHost::take_picker_request`] asked to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerRequest {
    /// `/model`: provider first, then that provider's model list, then
    /// per-model effort when it has >1.
    Model,
    /// `/effort`: effort list for the committed model only.
    Effort,
    /// `/providers`: provider list, then per-provider model visibility.
    Providers,
    Repository,
    /// `/resume`: the session list, picked in place.
    Sessions,
    /// `/agents`: the subagent picker for the active root's agent tree.
    Agents,
    /// `/resume <id>`: switch straight to that session.
    ResumeSession(String),
    /// Startup resume of a session whose workspace folder is gone: the three-way card.
    FolderGone {
        root: String,
    },
    /// D14: the launch home screen (projects + recent chats).
    Home,
    /// D5: the `/config` settings screen.
    Config,
    /// The one screen a start with no provider opens.
    FirstRun,
}

/// `/trust` command helper. It targets the active workspace and reports the
/// persisted policy result, so command routing cannot trust the process cwd
/// after a project switch.
pub async fn trust_active_workspace(host: &impl TurnHost) -> Result<String, String> {
    let root = host.active_directory().ok_or_else(|| {
        "No workspace is selected. Open a project before trusting it.".to_string()
    })?;
    match host.workspace_trust(&root).await? {
        rightkit_agent_policy::WorkspaceTrust::Trusted => {
            Ok(format!("Workspace is already trusted: {root}"))
        }
        _ => {
            host.trust_workspace(&root).await?;
            Ok(format!("Trusted workspace: {root}"))
        }
    }
}

/// Transcript notice for a subagent follow-up attempt (#140).
pub fn subagent_message_notice(agent: &AgentId, result: Result<(), String>) -> String {
    match result {
        Ok(()) => format!("Sent follow-up to agent {agent}."),
        Err(reason) => format!("Follow-up to agent {agent} not delivered: {reason}"),
    }
}

/// Execute one `/goal` command against the host's canonical goal API and
/// return display text for the transcript. Setting a goal leaves the host's
/// follow-up prompt queued for the normal turn-start path.
pub(crate) fn clipboard_copy_notice(text: &str) -> String {
    let env = rightkit_terminal_ui::terminal::capability::SystemEnv;
    let strategy = rightkit_terminal_ui::terminal::clipboard_strategy(&env);
    let result = if matches!(
        strategy,
        rightkit_terminal_ui::terminal::ClipboardStrategy::NativeWithOsc52Fallback
    ) {
        rightkit_doctor::probe::copy_to_clipboard(text)
            .map(|tool| format!("native:{tool}"))
            .or_else(|_| {
                let mut out = std::io::stdout();
                rightkit_terminal_ui::terminal::copy_via_osc52(&mut out, text, &env)
                    .map(|_| "OSC52 fallback".to_string())
                    .map_err(|error| error.to_string())
            })
    } else {
        let mut out = std::io::stdout();
        rightkit_terminal_ui::terminal::copy_via_osc52(&mut out, text, &env)
            .map(|_| "remote OSC52".to_string())
            .map_err(|error| error.to_string())
    };
    match result {
        Ok(_backend) => format!(
            "Copied to clipboard ({} characters, {} lines)",
            text.chars().count(),
            text.lines().count()
        ),
        Err(error) => format!("Clipboard copy failed: {error}"),
    }
}

pub(super) fn selection_point(
    session: &SessionState,
    column: u16,
    row: u16,
) -> Option<(usize, usize)> {
    let area = session.selection_area?;
    if column < area.x || column >= area.right() || row < area.y || row >= area.bottom() {
        return None;
    }
    let visible_start = session
        .selection_lines
        .len()
        .saturating_sub(area.height as usize);
    let line = visible_start + usize::from(row - area.y);
    let width = session.selection_lines.get(line)?.chars().count();
    Some((line, usize::from(column - area.x).min(width)))
}

pub(super) fn selection_text(session: &SessionState) -> Option<String> {
    let (mut start, mut end) = (session.selection_anchor?, session.selection_extent?);
    if (start.0, start.1) > (end.0, end.1) {
        std::mem::swap(&mut start, &mut end);
    }
    let mut selected = String::new();
    for row in start.0..=end.0 {
        let chars: Vec<char> = session.selection_lines.get(row)?.chars().collect();
        let from = if row == start.0 { start.1 } else { 0 };
        let to = if row == end.0 { end.1 } else { chars.len() };
        selected.extend(chars.get(from..to.min(chars.len()))?.iter());
        if row != end.0 {
            selected.push('\n');
        }
    }
    (!selected.is_empty()).then_some(selected)
}

pub(super) fn selection_bounds(session: &SessionState) -> Option<((usize, usize), (usize, usize))> {
    let (mut start, mut end) = (session.selection_anchor?, session.selection_extent?);
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    Some((start, end))
}

pub(super) fn word_selection(line: &str, column: usize) -> (usize, usize) {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let at = column.min(chars.len().saturating_sub(1));
    let whitespace = chars[at].is_whitespace();
    let mut start = at;
    let mut end = at + 1;
    while start > 0 && chars[start - 1].is_whitespace() == whitespace {
        start -= 1;
    }
    while end < chars.len() && chars[end].is_whitespace() == whitespace {
        end += 1;
    }
    (start, end)
}

pub async fn goal_command(host: &impl TurnHost, rest: &str) -> Result<String, String> {
    use crate::tui_projects::GoalCmd;
    let (op, text) = match crate::tui_projects::parse_goal_args(rest)? {
        GoalCmd::Show => ("get", None),
        GoalCmd::Set(text) => ("set", Some(text)),
        GoalCmd::Edit(text) => ("edit", Some(text)),
        GoalCmd::Pause => ("pause", None),
        GoalCmd::Resume => ("resume", None),
        GoalCmd::Clear => ("clear", None),
    };
    let snapshot = host.goal_op(op, text.as_deref()).await?;
    Ok(crate::tui_projects::goal_status_text(&snapshot))
}

/// The committed route selection, as the host authority last settled it.
/// Pending drafts live in [`TurnHost::pending_route_label`], never here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommittedRoute {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Real startup/context state a [`TurnHost`] can report through
/// [`TurnHost::readiness`]. `StartingContext` covers the InlineHost native connect,
/// which can block for minutes on a cold worker; `Failed` names the error
/// and is recoverable -- submitting again retries rather than repeating a
/// permanently cached failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostReadiness {
    StartingContext,
    Ready,
    /// Context (Membrane) is unavailable; turns run with no context
    /// injection and no shadow store. Not an error: the turn proceeds.
    Degraded {
        reason: String,
    },
    Failed {
        message: String,
    },
}

/// One entry paged back from the daemon's durable history ledger: its
/// sequence number (for cursor advancement) & optional display-ready line.
/// Non-display events still belong to the page & must advance its cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPageEntry {
    pub seq: i64,
    pub line: Option<String>,
}

/// Cursor for the next backwards page: the smallest sequence in the page we
/// just inserted (exclusive `before`), or `None` when the page was empty.
pub(super) fn next_paging_cursor(page: &[HistoryPageEntry]) -> Option<i64> {
    page.iter().map(|entry| entry.seq).min()
}

/// P2-5: scrollback paging state for the session whose transcript this view
/// currently shows — the durable-history cursor (smallest seq still needed),
/// whether the ledger has been exhausted, and how far eviction had advanced
/// when we last paged. All three fields describe ONE session's ledger, so a
/// session switch must rebind them together: a cursor or exhaustion flag
/// carried over from session A would otherwise page — or refuse to page —
/// session B's history.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct HistoryPaging {
    pub(super) cursor: Option<i64>,
    pub(super) exhausted: bool,
    pub(super) paged_through_evictions: usize,
}

impl HistoryPaging {
    /// Rebind the paging state to a different session's durable ledger.
    /// Called at the same moment the transcript view is cleared, so the next
    /// page fetch starts from the new session's newest seq (`before` falls
    /// back to `i64::MAX`) instead of a cursor that only means something in
    /// the session just left — and an `exhausted` flag earned on the old
    /// ledger cannot silence paging on the new one.
    pub(super) fn rebind_session(&mut self) {
        *self = Self::default();
    }
}

/// A still-moving typed projection rendered in the live tail region:
/// reasoning blocks and tool/exec cells whose streamed content updates in
/// place until the event stream settles them. Settled entries are moved
/// into the transcript as plain system text so they flush to scrollback
/// under the transcript's own drain contract — the two never double-paint.
pub(super) enum LiveCell {
    /// An open or just-settled reasoning block (`text` accumulates deltas).
    Reasoning { text: String, settled: bool },
    /// One or more grouped tool calls (`ExecCell` owns per-call state).
    Exec(ExecCell),
}

/// Upper bound on simultaneously live cells; a flood of unresolved calls
/// drops the oldest *settled* entries first so a stuck running call is
/// never silently evicted while still needed for output routing.
pub(super) const LIVE_CELL_MAX: usize = 16;

/// Settled tool cells kept for Ctrl+O to walk back to, and the most lines kept per cell.
pub(super) const TOOL_HISTORY_MAX_CELLS: usize = 64;

pub(super) const TOOL_HISTORY_MAX_LINES: usize = 400;

/// Upper bound on a single approval-preview payload (command, file content,
/// or unified diff) so a hostile or oversized tool argument cannot grow the
/// modal's retained state without bound.
pub(super) const APPROVAL_PREVIEW_MAX_CHARS: usize = 40_000;

pub(super) fn clip_approval_payload(text: &str) -> String {
    if text.chars().count() <= APPROVAL_PREVIEW_MAX_CHARS {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(APPROVAL_PREVIEW_MAX_CHARS).collect();
    // A cut inside a run of zero-width joiners must not leave the run next to the ellipsis, where
    // the display filter would take it for part of a script and let it through.
    let kept = clipped.trim_end_matches(['\u{200C}', '\u{200D}']).len();
    clipped.truncate(kept);
    clipped.push('…');
    clipped
}

/// The diff an exact-substring edit would make. Reads the file (bounded) so
/// the hunk carries real line numbers and context; any edit that does not
/// apply cleanly to what is on disk falls back to the bare replacement hunks,
/// never to a guess.
pub(super) fn edit_preview_change(
    path: &str,
    cwd: Option<&str>,
    edits: &[(String, String, bool)],
) -> rightkit_terminal_ui::render::diff::FileChange {
    use rightkit_terminal_ui::render::diff::FileChange;
    let full = {
        let candidate = std::path::PathBuf::from(path);
        match cwd {
            Some(dir) if candidate.is_relative() => std::path::Path::new(dir).join(candidate),
            _ => candidate,
        }
    };
    let before = std::fs::metadata(&full)
        .ok()
        .filter(|meta| meta.len() <= 512 * 1024)
        .and_then(|_| std::fs::read_to_string(&full).ok());
    if let Some(before) = before {
        let mut after = before.clone();
        let mut applied = true;
        for (old, new, replace_all) in edits {
            if old.is_empty() || !after.contains(old.as_str()) {
                applied = false;
                break;
            }
            after = if *replace_all {
                after.replace(old.as_str(), new)
            } else {
                after.replacen(old.as_str(), new, 1)
            };
        }
        if applied && after != before {
            return FileChange::replacement(&before, &after);
        }
    }
    let pairs: Vec<(String, String)> = edits
        .iter()
        .map(|(old, new, _)| (old.clone(), new.clone()))
        .collect();
    FileChange::from_replacements(&pairs)
}

/// `apply_patch`'s own format (`*** path` sets the file, `--- ` removes a
/// line, `+++ ` adds one, bare lines are context) as one unified diff per file,
/// so the card can colour it like any other diff. Line numbers are not known
/// from the patch, so hunks are numbered from 1.
pub(super) fn apply_patch_preview_changes(
    patch: &str,
) -> std::collections::BTreeMap<std::path::PathBuf, rightkit_terminal_ui::render::diff::FileChange>
{
    let mut files: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut current: Option<(String, Vec<String>, usize, usize)> = None;
    let mut flush = |current: &mut Option<(String, Vec<String>, usize, usize)>| {
        if let Some((name, body, old_n, new_n)) = current.take() {
            if !body.is_empty() {
                let entry = files.entry(name).or_default();
                entry.push_str(&format!(
                    "@@ -{},{old_n} +{},{new_n} @@\n",
                    usize::from(old_n > 0),
                    usize::from(new_n > 0)
                ));
                for row in body {
                    entry.push_str(&row);
                    entry.push('\n');
                }
            }
        }
    };
    for line in patch.lines() {
        if let Some(name) = line.strip_prefix("*** ") {
            flush(&mut current);
            current = Some((name.trim().to_string(), Vec::new(), 0, 0));
        } else if let Some((_, body, old_n, new_n)) = current.as_mut() {
            if let Some(rest) = line.strip_prefix("--- ") {
                body.push(format!("-{rest}"));
                *old_n += 1;
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                body.push(format!("+{rest}"));
                *new_n += 1;
            } else if line == "---" {
                body.push("-".to_string());
                *old_n += 1;
            } else if line == "+++" {
                body.push("+".to_string());
                *new_n += 1;
            } else {
                body.push(format!(" {line}"));
                *old_n += 1;
                *new_n += 1;
            }
        }
    }
    flush(&mut current);
    files
        .into_iter()
        .map(|(name, hunks)| {
            let diff = format!("--- a/{name}\n+++ b/{name}\n{hunks}");
            (
                std::path::PathBuf::from(name),
                rightkit_terminal_ui::render::diff::FileChange::update(diff),
            )
        })
        .collect()
}

/// Text from the model inside a line the card writes. Quoted when it holds a line break, another
/// control character or the card's own separator, so it cannot pass for a line or field of its own.
pub(super) fn quoted_if_misleading(text: &str) -> String {
    if text.chars().any(|c| c.is_control() || c == '·') {
        serde_json::Value::from(text).to_string()
    } else {
        text.to_string()
    }
}

/// `text` cut to `max` characters, saying how many are left out.
pub(super) fn cut_with_count(text: &str, max: usize) -> String {
    let left_out = text.chars().count().saturating_sub(max);
    if left_out == 0 {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}… ({left_out} more characters)")
}

/// `name · k: v · k2: v2` for a tool the card has no preview for: the true tool name first, then
/// every argument of the call. Each one is cut on its own, so a long one cannot push out the rest.
pub(super) fn generic_description(call_name: &str, arguments_json: &str) -> String {
    let name = match call_name.trim() {
        "" => "unnamed tool".to_string(),
        name => quoted_if_misleading(&cut_with_count(name, 200)),
    };
    let fields: Vec<String> = match serde_json::from_str(arguments_json) {
        Ok(serde_json::Value::Object(map)) => {
            // What an `mcp_call` sends lies one level down.
            let (nested, top): (Vec<_>, Vec<_>) = map
                .into_iter()
                .partition(|(key, value)| key == "arguments" && value.is_object());
            let nested = nested
                .into_iter()
                .filter_map(|(_, value)| match value {
                    serde_json::Value::Object(map) => Some(map),
                    _ => None,
                })
                .flatten()
                .map(|(key, value)| (format!("arguments.{key}"), value));
            // A key that only looks like a nested one is quoted.
            let top = top
                .into_iter()
                .map(|(key, value)| match key.strip_prefix("arguments.") {
                    Some(_) => (format!("{key:?}"), value),
                    None => (key, value),
                });
            let mut fields: Vec<_> = top.chain(nested).collect();
            // What the call acts on first, so many other arguments cannot push it out of sight.
            fields.sort_by_key(|(key, _)| {
                const FIRST: [&str; 12] = [
                    "name",
                    "command",
                    "cmd",
                    "url",
                    "host",
                    "to",
                    "path",
                    "file_path",
                    "source",
                    "destination",
                    "operation",
                    "operations",
                ];
                let key = key.strip_prefix("arguments.").unwrap_or(key);
                FIRST
                    .iter()
                    .position(|first| *first == key)
                    .unwrap_or(FIRST.len())
            });
            fields
                .iter()
                .map(|(key, value)| {
                    let value = match value {
                        serde_json::Value::String(text) => {
                            quoted_if_misleading(&cut_with_count(text, 400))
                        }
                        other => cut_with_count(&other.to_string(), 400),
                    };
                    format!(
                        "{}: {value}",
                        quoted_if_misleading(&cut_with_count(key, 60))
                    )
                })
                .collect()
        }
        _ if arguments_json.trim().is_empty() => Vec::new(),
        _ => vec![format!(
            "arguments: {}",
            quoted_if_misleading(arguments_json)
        )],
    };
    let mut description = name;
    for field in fields {
        description.push_str(" · ");
        description.push_str(&field);
    }
    clip_approval_payload(&description)
}

/// What the runtime itself says about a call, as card lines, from the `effects` of a
/// `toolApprovalRequested` event. An answer the runtime does not know is left out, not guessed.
#[doc(hidden)]
pub fn approval_facts(event: &serde_json::Value) -> Vec<String> {
    use rightkit_agent_engine_protocol::{ApprovalEffects, ApprovalFactValue};
    const MAX_PATHS: usize = 6;
    let Some(effects) = event
        .get("effects")
        .and_then(|effects| serde_json::from_value::<ApprovalEffects>(effects.clone()).ok())
    else {
        return Vec::new();
    };
    let mut facts = Vec::new();
    if !effects.changes.is_empty() {
        let shown: Vec<String> = effects
            .changes
            .iter()
            .take(MAX_PATHS)
            .map(|path| quoted_if_misleading(path))
            .collect();
        let more = match effects.changes.len().saturating_sub(MAX_PATHS) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        facts.push(format!(
            "changes {}: {}{more}",
            effects.changes_summary,
            shown.join(", ")
        ));
    } else if !effects.changes_summary.is_empty()
        && !matches!(
            event
                .pointer("/call/name")
                .and_then(serde_json::Value::as_str)
                .and_then(previewed_tool),
            Some(PreviewedTool::Shell)
        )
    {
        // Of a command the summary says only that its effect is not known in advance.
        facts.push(quoted_if_misleading(&effects.changes_summary));
    }
    if effects.leaves_sandbox.value == ApprovalFactValue::Yes {
        facts.push(format!(
            "leaves the sandbox: {}",
            effects.leaves_sandbox.reason
        ));
    }
    if effects.can_be_undone.value == ApprovalFactValue::No {
        facts.push(format!(
            "cannot be undone: {}",
            effects.can_be_undone.reason
        ));
    }
    facts
}

/// The tools the card has a preview for, by the name the runtime dispatches them under. The
/// capitalised names are a vendor CLI's own tools, which ask through the same event.
pub(super) enum PreviewedTool {
    Shell,
    Write { path_key: &'static str },
    Edit { path_key: &'static str },
    MultiEdit { path_key: &'static str },
    ApplyPatch,
}

pub(super) fn previewed_tool(call_name: &str) -> Option<PreviewedTool> {
    Some(match call_name {
        "shell" | "powershell" | "Bash" | "bash" => PreviewedTool::Shell,
        "write_file" => PreviewedTool::Write { path_key: "path" },
        "edit_file" => PreviewedTool::Edit { path_key: "path" },
        "multi_edit" => PreviewedTool::MultiEdit { path_key: "path" },
        "Write" => PreviewedTool::Write {
            path_key: "file_path",
        },
        "Edit" => PreviewedTool::Edit {
            path_key: "file_path",
        },
        "MultiEdit" => PreviewedTool::MultiEdit {
            path_key: "file_path",
        },
        "apply_patch" => PreviewedTool::ApplyPatch,
        _ => return None,
    })
}

/// Build the typed preview the approval overlay renders for a canonical
/// `toolApprovalRequested` call, and a line of the host's own about it when there is one.
///
/// The tool's true name alone chooses the preview, and each preview reads only the arguments that
/// tool reads. The runtime passes unknown arguments through, so a `command` on `write_file` or a
/// `writes` on `shell` is text the model added and says nothing about what will happen. Every
/// other tool, and a call the tool itself would refuse, is described by name with all its
/// arguments. `ApprovalRequest::new` re-sanitizes every string, so this mapper never needs its own
/// escape pass.
pub(super) fn approval_kind_for_call(
    call_name: &str,
    arguments_json: &str,
    proposed_change: Option<&str>,
    default_cwd: Option<&str>,
) -> (ApprovalKind, Option<String>) {
    let args: serde_json::Value = serde_json::from_str(arguments_json).unwrap_or_default();
    let preview = previewed_tool(call_name)
        .and_then(|tool| tool_preview(tool, &args, proposed_change, default_cwd));
    preview.unwrap_or_else(|| {
        (
            ApprovalKind::Generic {
                description: generic_description(call_name, arguments_json),
            },
            None,
        )
    })
}

pub(super) fn tool_preview(
    tool: PreviewedTool,
    args: &serde_json::Value,
    proposed_change: Option<&str>,
    default_cwd: Option<&str>,
) -> Option<(ApprovalKind, Option<String>)> {
    use rightkit_terminal_ui::render::diff::FileChange;
    let text = |value: &serde_json::Value, key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    // The model's own words; the card labels them so.
    let reason = ["reason", "justification", "description"]
        .iter()
        .find_map(|key| text(args, key));
    let one_file = |path: String, change: FileChange| ApprovalKind::Patch {
        changes: std::collections::BTreeMap::from([(std::path::PathBuf::from(path), change)]),
        cwd: std::path::PathBuf::new(),
        reason: reason.clone(),
    };
    // The tool's own diff, computed where it will run. A clipped diff is not used: it would no
    // longer parse. A diff against nothing is the tool's answer for a new file and for one it
    // could not read alike, so the file on disk decides that case.
    let tool_diff = proposed_change
        .filter(|diff| diff.len() <= APPROVAL_PREVIEW_MAX_CHARS)
        .and_then(FileChange::from_tool_diff);
    let edit = |item: &serde_json::Value| {
        Some((
            text(item, "old_string")?,
            text(item, "new_string")?,
            item.get("replace_all")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        ))
    };
    Some(match tool {
        PreviewedTool::Shell => {
            let command = text(args, "command").filter(|command| !command.trim().is_empty())?;
            // The tool reads `workdir` only when the host turned it on; otherwise the command runs
            // in the session's folder whatever the call says.
            let cwd = text(args, "workdir")
                .filter(|_| rightkit_agent_coding_tools::shell::shell_workdir())
                .map(|dir| quoted_if_misleading(&dir))
                .or_else(|| default_cwd.map(str::to_string));
            (
                ApprovalKind::Exec {
                    command: clip_approval_payload(&command),
                    cwd,
                    reason,
                    writes: None,
                    network: None,
                },
                None,
            )
        }
        PreviewedTool::Edit { path_key } => {
            let path = text(args, path_key)?;
            let edits = [edit(args)?];
            let change =
                tool_diff.unwrap_or_else(|| edit_preview_change(&path, default_cwd, &edits));
            (one_file(path, change), None)
        }
        PreviewedTool::MultiEdit { path_key } => {
            let path = text(args, path_key)?;
            let edits: Vec<_> = args
                .get("edits")?
                .as_array()?
                .iter()
                .map(edit)
                .collect::<Option<_>>()?;
            if edits.is_empty() {
                return None;
            }
            let change =
                tool_diff.unwrap_or_else(|| edit_preview_change(&path, default_cwd, &edits));
            (one_file(path, change), None)
        }
        PreviewedTool::ApplyPatch => {
            let patch =
                rightkit_agent_coding_tools::apply_patch::native_patch(&text(args, "patch")?)?;
            let changes = apply_patch_preview_changes(&clip_approval_payload(&patch));
            if changes.is_empty() {
                return None;
            }
            // The preview is cut at a size limit; the files behind the cut are named all the same.
            let hidden: Vec<String> = rightkit_agent_coding_tools::apply_patch::patch_files(&patch)
                .iter()
                .filter(|file| !changes.contains_key(std::path::Path::new(file.trim())))
                .map(|file| quoted_if_misleading(file))
                .collect();
            let cut = patch.chars().count() > APPROVAL_PREVIEW_MAX_CHARS;
            let note = cut.then(|| {
                let mut note = "the patch is too long to show whole".to_string();
                if !hidden.is_empty() {
                    note.push_str("; it also changes ");
                    note.push_str(&cut_with_count(&hidden.join(", "), 1000));
                }
                note
            });
            (
                ApprovalKind::Patch {
                    changes,
                    cwd: std::path::PathBuf::new(),
                    reason,
                },
                note,
            )
        }
        PreviewedTool::Write { path_key } => {
            let path = text(args, path_key)?;
            let content = text(args, "content")?;
            // The engine numbers an empty old side from 1, other diff writers from 0.
            let against_nothing = proposed_change.is_some_and(|diff| {
                diff.lines()
                    .any(|line| line.starts_with("@@ -0,0 ") || line.starts_with("@@ -1,0 "))
            });
            if let Some(change) = tool_diff.filter(|_| !against_nothing) {
                return Some((one_file(path, change), None));
            }
            // Over an existing file this is a replacement, not an add: show a real
            // diff when the old text can be read, else say plainly it overwrites.
            let full = {
                let candidate = std::path::PathBuf::from(&path);
                match default_cwd {
                    Some(dir) if candidate.is_relative() => {
                        std::path::Path::new(dir).join(candidate)
                    }
                    _ => candidate,
                }
            };
            let existing = std::fs::metadata(&full).ok().filter(|meta| meta.is_file());
            let before = existing
                .as_ref()
                .filter(|meta| meta.len() <= 512 * 1024)
                .and_then(|_| std::fs::read_to_string(&full).ok());
            let (change, note) = match (&existing, &before) {
                (Some(_), Some(before)) if *before != content => (
                    FileChange::replacement(before, &clip_approval_payload(&content)),
                    None,
                ),
                (Some(_), _) => {
                    let size = match &before {
                        Some(before) => format!("{} lines", before.lines().count()),
                        None => "too large or unreadable to diff".to_string(),
                    };
                    (
                        FileChange::add(clip_approval_payload(&content)),
                        Some(format!("overwrites existing file ({size})")),
                    )
                }
                (None, _) => (FileChange::add(clip_approval_payload(&content)), None),
            };
            (one_file(path, change), note)
        }
    })
}

/// The policy's own reason for asking, from the runtime-reported policy
/// source. Only sources whose meaning is known are worded; anything else is
/// shown as the source itself rather than paraphrased, and an absent source
/// yields no reason at all.
pub(super) fn approval_policy_reason(
    policy_source: Option<&str>,
    kind: &ApprovalKind,
) -> Option<String> {
    let source = policy_source?.trim();
    if source.is_empty() {
        return None;
    }
    // (subject, verb) agree: "shell commands need", "this action needs".
    let (subject, verb) = match kind {
        ApprovalKind::Exec { .. } => ("shell commands", "need"),
        ApprovalKind::Patch { .. } => ("file changes", "need"),
        ApprovalKind::Generic { .. } => ("this action", "needs"),
    };
    Some(match source {
        "mode:ask" => format!("{subject} {verb} approval in Ask mode"),
        "mode:accept-edits" => format!("{subject} {verb} approval in Accept edits mode"),
        "mode:auto-safe" => format!("{subject} {verb} approval in Auto mode"),
        "mode:plan" => format!("{subject} {verb} approval in Plan mode"),
        other => format!("policy {other} requires approval"),
    })
}

/// A short human subject for a request, used by its decision record
/// (`✗ rejected shell · echo hi`). Never raw JSON: the tool's true name, with a
/// command or a path when the typed preview has one.
pub(super) fn approval_subject(kind: &ApprovalKind, call_name: &str) -> String {
    let clip = |text: &str| {
        let line = text.lines().next().unwrap_or("").trim();
        if line.chars().count() > 72 {
            let mut cut: String = line.chars().take(71).collect();
            cut.push('…');
            cut
        } else {
            line.to_string()
        }
    };
    match kind {
        ApprovalKind::Exec { command, .. } => format!("{call_name} · {}", clip(command)),
        ApprovalKind::Patch { changes, .. } => match changes.keys().next() {
            Some(path) => format!("{call_name} · {}", clip(&path.display().to_string())),
            None => call_name.to_string(),
        },
        ApprovalKind::Generic { description } => clip(if call_name.trim().is_empty() {
            description
        } else {
            call_name
        }),
    }
}

/// Calls that started together, as `(call_id, name, args)`.
pub(super) type CallBatch = Vec<(String, String, String)>;

/// The composer's in-flight `@` file search, boxed for the event loop.
pub(super) type FileSearchFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<Output = (String, Vec<rightkit_terminal_ui::composer::FileMatch>)>
            + 'a,
    >,
>;

/// The resume picker's in-flight content search, boxed for the event loop.
pub(super) type ContentSearchFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = (String, Vec<(String, String, String)>)> + 'a>,
>;

/// S:I3/S:I6 — the typed session state the host owns beside the transcript.
///
/// [`Transcript`] holds `(Speaker, String)` lines: exactly right for
/// scrollback, useless for asking "which model is producing this turn?" or
/// "is anything still open?". [`Timeline`] (S:I3) is the typed answer to
/// those, and [`IdentityStrip`] (S:I6) is a projection of it. Bundled into
/// one struct because every host path that records a session event needs
/// all of it and `handle_event` is already at its argument budget.
pub(super) struct SessionState {
    pub(super) theme: Theme,
    /// Authority-facing pending list `(session, request_id)`, kept because
    /// the overlay alone cannot answer "is there a pending approval for
    /// THIS session" once deferred requests close its current view.
    pub(super) pending_approvals: std::collections::VecDeque<(String, String)>,
    /// Stage-3 modal approval queue bound to `active_session`. It never
    /// executes; it emits intents the host maps onto `resolve_approval`.
    pub(super) approval_overlay: ApprovalOverlay,
    /// Exact allow rule each pending request's "always allow" option installs.
    pub(super) approval_allow_rules: std::collections::HashMap<
        String,
        (
            rightkit_terminal_ui::render::allow_rule::AllowRule,
            ApprovalKind,
        ),
    >,
    /// Permission rules read when the latest approval arrived; `None` means
    /// unknown, and unknown withholds "always allow".
    pub(super) deny_rules: Option<Vec<PermissionRuleView>>,
    /// Set when a new approval request was enqueued: the drive loop must
    /// drain buffered input before the modal's first draw so keystrokes
    /// typed against the pre-modal screen can never decide the request.
    pub(super) quarantine_input: bool,
    /// Whether the composer held unsent text after the last input event. An
    /// approval card that arrives over a draft must not be answered by the
    /// next letter the user was already typing.
    pub(super) composer_has_text: bool,
    pub(super) approval_input_safe: bool,
    pub(super) pending_question: Option<PendingQuestion>,
    pub(super) pending_credential: Option<PendingCredential>,
    pub(super) pending_elicitation: Option<PendingElicitation>,
    pub(super) pending_plan: Option<PendingPlan>,
    /// D2: first-launch "Trust this folder? (yes/no)" card for an untrusted workspace root.
    pub(super) pending_trust: Option<String>,
    /// Ctrl+L: the next frame clears the visible screen (session and scrollback history stay).
    pub(super) clear_screen_requested: bool,
    /// Ctrl+Z then `fg`: the shell owned the screen while the app was stopped, so the next frame
    /// repaints it whole (inline: as Ctrl+L; fullscreen: re-enters the alternate screen).
    pub(super) resumed_from_suspend: bool,
    /// In-flight typed projections (reasoning, exec/tool cells).
    pub(super) live_cells: Vec<LiveCell>,
    /// When the open reasoning block began, so its row can say how long it took.
    pub(super) reasoning_started: Option<Instant>,
    /// What the running turn has done, for the row that closes it: calls seen, shell commands
    /// among them and the files its edits named.
    pub(super) turn_calls: std::collections::HashSet<String>,
    pub(super) turn_commands: std::collections::HashSet<String>,
    pub(super) turn_files: std::collections::HashSet<String>,
    /// `call_id` → index into `live_cells` for routing tool updates; the
    /// cells worker's `ExecCell` deliberately exposes no id-membership
    /// probe, so the host tracks the association itself.
    pub(super) exec_cell_index: std::collections::HashMap<String, usize>,
    /// Per-call start times so settled exec cells carry a real duration.
    pub(super) exec_started: std::collections::HashMap<String, Instant>,
    /// Calls that have streamed output.
    pub(super) exec_output_streamed: std::collections::HashSet<String>,
    /// The open route picker (`/model`, `/effort`), if any.
    pub(super) model_picker: Option<ModelPicker>,
    /// The open `/providers` visibility manager, if any.
    pub(super) providers_picker: Option<ProvidersPicker>,
    pub(super) repository_picker: Option<rightkit_terminal_ui::nav::ListPicker>,
    pub(super) repository_choices: Vec<String>,
    /// D14/D15/D5: project home, sidebar and settings overlays + `[tui]`.
    pub(super) proj: crate::tui_projects::ProjUi,
    /// Live child-agent list shown directly below the composer.
    pub(super) subagents: LiveSubagentsPanel,
    /// A190: elapsed-time registry for active tools (chip + rows).
    pub(super) running_tools: rightkit_terminal_ui::running_panel::RunningRegistry,
    pub(super) subagents_focused: bool,
    /// A070/P-16: the interactive PTY process the keyboard is attached to.
    pub(super) pty: Option<rightkit_terminal_ui::pty_attach::PtyAttach>,
    /// #126: the attach pane entered the alternate screen (leave it on detach).
    pub(super) pty_modal: bool,
    pub(super) active_agent: Option<AgentId>,
    pub(super) selection_area: Option<Rect>,
    pub(super) selection_lines: Vec<String>,
    pub(super) selection_anchor: Option<(usize, usize)>,
    pub(super) selection_extent: Option<(usize, usize)>,
    pub(super) last_selection_click: Option<(usize, usize, Instant, u8)>,
    /// A left press landed in the transcript, so its drag and release extend that selection; a press anywhere
    /// else (the composer) is left to the components below.
    pub(super) transcript_drag: bool,
    pub(super) copy_picker: Option<CopyPickerState>,
    pub(super) selected_copy_message: Option<usize>,
    pub(super) inspection: Option<crate::tui_inspection::InspectionState>,
    pub(super) session_action_picker: Option<rightkit_terminal_ui::nav::ListPicker>,
    /// D3: the open Esc-Esc rewind picker, if any.
    pub(super) rewind: Option<rewind::RewindFlow>,
    /// `/undo` rewound the session and no turn has run since: `/redo` can
    /// put it back. Any new turn clears it.
    pub(super) redo_available: bool,
    pub(super) session_action_id: Option<String>,
    pub(super) session_action_kinds: Vec<&'static str>,
    pub(super) pending_rename: Option<String>,
    /// Typed history, folded by `reducer`.
    pub(super) timeline: Timeline,
    pub(super) reducer: TimelineReducer,
    /// Projection of the timeline's latest route decision.
    pub(super) identity: IdentityStrip,
    /// Whether latest route attribution came from the daemon event stream.
    /// Navigation is only a startup/fallback seed; it must not overwrite an
    /// event-persisted decision when its refresh is stale or view-scoped.
    pub(super) authoritative_route: bool,
    /// The session the current route is attributed to. Also the key the
    /// composer's per-view draft is stored under (S:I7).
    pub(super) active_session: String,
    /// Latest host startup readiness, shown in the footer rather than the
    /// transcript. `None` until the host reports (or for hosts without one).
    pub(super) readiness: Option<HostReadiness>,
    /// Admission time, including context preparation and provider wait.
    pub(super) working_started: Option<Instant>,
    /// A turn that just ended: its last events (usage, rate limit) are still being read from the
    /// daemon, and they are live, not history, until this passes.
    pub(super) live_tail_until: Option<Instant>,
    /// Latest real runtime signal (failure, retry, compaction, verify) for
    /// the working line; cleared when a turn starts or settles.
    pub(super) working_signal: Option<rightkit_terminal_ui::transcript::timeline::RunSignal>,
    /// A failure kept on the working row after its turn settles, with the
    /// elapsed seconds at failure. Cleared by the next submit or Esc.
    pub(super) failed_hold: Option<(rightkit_terminal_ui::transcript::timeline::RunSignal, u64)>,
    /// Latest bold reasoning-summary heading (Codex-style status header).
    pub(super) reasoning_heading: Option<String>,
    /// Raw reasoning text of the open block, scanned for its heading.
    pub(super) reasoning_buf: String,
    /// Tool calls currently running: `(call_id, activity label)`.
    pub(super) active_tools: Vec<(String, String)>,
    /// Activity label of a tool call the model is still writing (from its streamed arguments),
    /// for the working line until the call itself starts.
    pub(super) pending_tool_label: Option<String>,
    /// Raw text of the messages queued behind the running turn, oldest
    /// first. Shown above the composer; never in the transcript until sent.
    pub(super) queued_preview: Vec<String>,
    /// Latest usage accounting, for the footer's context gauge: fraction of
    /// the context window in use (`0.0..=1.0`).
    pub(super) context_fraction: Option<f64>,
    /// Cumulative priced cost for active session; None means unavailable.
    pub(super) cost_usd: Option<f64>,
    /// True when `cost_usd` is the provider's own charge, not a price-table estimate.
    pub(super) cost_billed: bool,
    /// Latest non-"allowed" vendor rate-limit state for the footer; cleared
    /// when the account reports "allowed".
    pub(super) rate_limit: Option<RateLimitState>,
    /// Latest prompt size and how much of it the provider served from cache.
    pub(super) last_prompt: Option<(i64, i64)>,
    /// Human subject per pending approval (`shell · echo hi`), for its
    /// decision record.
    pub(super) approval_subjects: std::collections::HashMap<String, String>,
    /// Approvals the user answered with "allow for this session".
    pub(super) session_grants: std::collections::HashSet<String>,
    /// Approvals the user answered with "always allow" (a rule was installed).
    pub(super) always_grants: std::collections::HashSet<String>,
    /// Tool name and arguments per pending approval, so a denied call with no
    /// row of its own still gets its one `denied` row.
    pub(super) approval_calls: std::collections::HashMap<String, (String, String)>,
    /// How an approval settled (call id to `allowed once` ...): the outcome is
    /// a field on the action row, applied whenever the row is built.
    pub(super) pending_permissions: std::collections::HashMap<String, String>,
    /// The viewed agent tree, for the cast tree in the transcript area and the
    /// `N models` footer block. Refreshed on every draw from the nav tree.
    pub(super) cast: Option<AgentNode>,
    /// Calls whose result row already reached the transcript, so a repeated
    /// delivery of the same result (live plus durable) never paints twice.
    pub(super) settled_tool_calls: std::collections::HashSet<String>,
    /// Session directory shell calls run in, for the approval card's
    /// `runs in` line when the call itself names none.
    pub(super) approval_cwd: Option<String>,
    /// An Esc rejection already announced its own stop; the runtime's
    /// follow-up `Turn interrupted` notice for it is dropped so one stop
    /// notice shows, not two.
    pub(super) swallow_interrupt_notice: bool,
    /// Answer text already settled because a user row landed mid-answer. The completed message
    /// still carries it, so it is stripped from there.
    pub(super) answer_before_user_row: String,
    /// When the host launched, for the startup clock on a long context start.
    pub(super) started_at: Instant,
    /// Calls that started together (one batch) as `(call_id, name, args)`
    /// with the batch's first start; merged into one parallel cell.
    pub(super) batch: Option<(Instant, CallBatch)>,
    /// Full (ctrl+o) lines of the most recently settled reasoning/exec cell.
    pub(super) expandable: Option<Vec<rightkit_terminal_ui::ratatui::text::Line<'static>>>,
    /// Full lines of the last settled tool cells (newest last, numbered), so Ctrl+O can walk back to an older call
    /// after the latest one is shown. Bounded in cells and in lines per cell.
    pub(super) tool_history:
        std::collections::VecDeque<(u64, Vec<rightkit_terminal_ui::ratatui::text::Line<'static>>)>,
    pub(super) tool_serial: u64,
    /// Serial of the cell Ctrl+O showed last; the next press shows the newest cell older than it.
    pub(super) expand_cursor: Option<u64>,
    /// Serial of the tool cell `expandable` holds (None when it holds a reasoning block).
    pub(super) expandable_serial: Option<u64>,
    /// Plan/todo list, rebuilt from durable `todo_write` calls (live and
    /// replayed on resume) and from `rehydrate_tasks`; `/plan` shows it.
    pub(super) todo_overlay: rightkit_terminal_ui::todo_overlay::TodoOverlay,
    /// #136 panes: observability (Alt+O), diff review (Alt+D/]/[/A/R), PR/CI band (Alt+B).
    pub(super) panes: crate::tui_panes::PaneState,
    /// `/raw` or its key asked to switch between the full layout and append-only output; the drive loop applies it.
    pub(super) raw_toggle: bool,
    /// `collapse_turns` (Alt+C): expanded tool output of finished turns is folded away.
    pub(super) fold_turns: bool,
    /// Releases a streamed answer line by line, catching up on a big backlog (A219).
    pub(super) pacer: rightkit_terminal_ui::transcript::pacer::StreamPacer,
    /// The folder-gone card came from the launch resume, so Cancel leaves the terminal.
    pub(super) quit_on_gone_cancel: bool,
    /// The `[tui] statusline-command` script and its latest line (B-statusscript).
    pub(super) status_script: crate::tui_status_script::StatusScript,
    pub(super) plugin_slots: crate::tui_plugin_slots::PluginSlotFeed,
    /// `read_file` / `view_image` calls on a `.png` path, by call id (B-cximages); a finished one
    /// moves to `images_to_show`, which the drive loop paints when the terminal speaks Kitty graphics.
    pub(super) image_candidates: std::collections::HashMap<String, String>,
    pub(super) images_to_show: Vec<String>,
    /// The screen is to be cleared and the settled chat repainted (fold or unfold).
    pub(super) reprint_request: bool,
    /// Whether the running turn has shown any outcome (answer, tool, notice,
    /// failure). A turn that ends without one is reported, never left silent.
    pub(super) turn_outcome_seen: bool,
    /// Last known terminal width, for computing expanded lines at settle.
    pub(super) width_hint: u16,
    /// Last `(model, actor)` a route divider was drawn for.
    pub(super) divider_route: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub(super) struct CopyPickerState {
    pub(super) markdown: String,
    pub(super) code_blocks: Vec<(Option<String>, String)>,
    pub(super) writing_block: bool,
}

#[derive(Clone)]
pub(super) struct PendingQuestion {
    pub(super) question_id: String,
    pub(super) prompts: Vec<rightkit_terminal_ui::transcript::timeline::UserQuestionPrompt>,
    pub(super) current: usize,
    pub(super) answers: serde_json::Map<String, serde_json::Value>,
    pub(super) answer_text: String,
    /// Highlighted row: `0..options.len()` are options, `options.len()` is
    /// the "type my own answer" row.
    pub(super) selected: usize,
    /// Multi-select toggles for the current prompt (option index).
    pub(super) toggled: Vec<usize>,
}

pub(super) struct PendingPlan {
    pub(super) plan_id: String,
    pub(super) plan: String,
    pub(super) decision: Option<bool>,
    /// With an approval: also clear the earlier conversation from the model's context (`c`).
    pub(super) clear_context: bool,
}

pub(super) struct PendingCredential {
    pub(super) session_id: String,
    pub(super) request_id: String,
    pub(super) provider: String,
    pub(super) reason: String,
    pub(super) secret: String,
}

pub(super) fn credential_prompt_for_provider(provider: &str) -> String {
    match provider.trim().to_ascii_lowercase().as_str() {
        "cloudflare" => "Provide Cloudflare credential to continue.".to_string(),
        "flyio" | "fly.io" => "Provide Fly.io credential to continue.".to_string(),
        _ => format!("Provide credential for {} to continue.", provider.trim()),
    }
}

pub(super) struct PendingElicitation {
    pub(super) session_id: String,
    pub(super) request_id: String,
    pub(super) server_name: String,
    pub(super) message: String,
    pub(super) mode: rightkit_agent_engine_protocol::ElicitationRequest,
    pub(super) content: String,
    /// Field-by-field form for a schema it can represent; `None` falls back
    /// to raw JSON entry in `content`.
    pub(super) form: Option<rightkit_terminal_ui::render::elicitation_form::ElicitationForm>,
}

/// The answer still being written: notices and cells do not end it, a user row does.
pub(super) fn open_answer(transcript: &Transcript) -> Option<&Message> {
    transcript
        .live_messages()
        .filter(|m| m.speaker != Speaker::System)
        .last()
        .filter(|m| m.speaker == Speaker::Assistant && !m.finalized)
}
