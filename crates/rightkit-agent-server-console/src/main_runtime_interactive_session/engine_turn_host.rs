use super::*;

/// Print host output while pausing the TUI's raw mode. Raw mode turns
/// `'\n'` into a bare line-feed (stair-stepped output) and suppresses
/// echo, so direct prints mid-session garble unless raw mode is lifted
/// around them. Command/help/picker output now travels through
/// `EngineTurnHost::enqueue_text` (the bounded host-event queue drained
/// by `poll_timeline_events`) instead — this helper's only remaining
/// consumer was removed with the 1C renderer-ownership work.
///
/// Bridges [`crate::tui_host::TurnHost`] to the concrete engine: owns the
/// per-turn model-switch bookkeeping ([`rightkit_agent_orchestration::coding::SessionTurnModel`])
/// behind a mutex so `spawn_turn`/`execute_command` can take `&self` (the
/// trait's contract -- see its doc for why) while still mutating turn
/// state, and resolves/gates commands through the one shared registry
/// (`crate::cli::command_registry`) exactly as `classify_line` used to
/// hand-match, so a slash command typed into the TUI and one typed into
/// this file's own test harness resolve identically.
pub(in super::super) struct EngineTurnHost {
    pub(in super::super) session_id: String,
    pub(in super::super) provider: String,
    pub(in super::super) plain_output: bool,
    pub(in super::super) reduced_motion: bool,
    pub(in super::super) turn_model:
        std::sync::Mutex<rightkit_agent_orchestration::coding::SessionTurnModel>,
    /// Exclusive-pause handshake shared with the TUI input reader.
    /// `/onboard` requests it and BLOCKS until the reader has exited
    /// poll/read and acknowledged (P1-10), so the flow's line-based
    /// prompts own the tty instead of racing the crossterm reader.
    pub(in super::super) input_pause_handle:
        std::sync::Mutex<Option<std::sync::Arc<crate::tui_host::InputPause>>>,
    /// One-shot "a blocking command paused input; the drive loop must drop
    /// queued events when the command returns" (see `take_input_drain`).
    pub(in super::super) input_drain_pending: std::sync::atomic::AtomicBool,
    /// Lazily-resolved feed connection for explicit ServiceHost sessions.
    /// InlineHost never resolves or reuses a daemon connection.
    pub(in super::super) daemon:
        std::sync::Mutex<Option<std::sync::Arc<super::super::DaemonSessionClient>>>,
    pub(in super::super) service_context_reason: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    /// R26: who the daemon says hosts Membrane's resident, for the footer under an
    /// explicit ServiceHost. Read at start and again every 30 s while the option is on.
    pub(in super::super) service_context_host: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    /// Base URL + token captured when the daemon client resolves, so the
    /// P2-5 scrollback pager can call the shared page helper directly.
    pub(in super::super) stream_endpoint: std::sync::Mutex<Option<(String, String)>>,
    /// The session this host's turns target. Switched by `switch_session`
    /// (P1-5 sideways movement) without touching the session being left.
    pub(in super::super) active_session_id: std::sync::Mutex<String>,
    pub(in super::super) turn_cancellation:
        std::sync::Mutex<Option<std::sync::Arc<super::super::RunCancellation>>>,
    /// The turn of a sub-agent chat, which runs beside the root turn's control.
    pub(in super::super) agent_turn:
        std::sync::Mutex<Option<std::sync::Arc<super::super::RunCancellation>>>,
    /// #132: tool/model overrides of the custom command whose expanded
    /// prompt the next matching turn submits.
    pub(in super::super) pending_command_turn:
        std::sync::Mutex<Option<crate::custom_commands::TurnOverrides>>,
    /// Live projection deltas drained from the turn's live stream, held
    /// until the durable cursor reaches their anchor seq so they render
    /// after the committed facts they follow (EVT-002).
    pub(in super::super) live_pending:
        std::sync::Mutex<Vec<(std::time::Instant, serde_json::Value)>>,
    /// Last-seen event sequence per VIEWED agent (P1-5 live transcript).
    /// Seeded by `fetch_agent_transcript` on Descend, advanced by
    /// `poll_agent_transcript`; a session switch drops the view and a
    /// later Descend re-seeds from scratch.
    pub(in super::super) viewed_cursors: std::sync::Mutex<std::collections::HashMap<String, i64>>,
    /// Last raw daemon sequence folded into each active-session S:I3
    /// timeline. Kept apart from viewed-agent cursors: one is semantic
    /// session state, one is a display-only agent excerpt.
    pub(in super::super) timeline_cursors: std::sync::Mutex<std::collections::HashMap<String, i64>>,
    /// Where the replay of a session just switched to begins: the oldest seq of its newest stored page and
    /// whether nothing older is stored. Taken once by the view (`take_resume_floor`), which pages older
    /// history from there in the transcript reader.
    pub(in super::super) resume_floor: std::sync::Mutex<Option<(i64, bool)>>,
    /// Failure backoff for the service-host branch of `poll_timeline_events`.
    pub(in super::super) timeline_poll_backoff: std::sync::Mutex<TimelinePollBackoff>,
    /// KRN defect #4: real InlineHost startup/context readiness, shared
    /// between the background warm-up kicked off at TUI start and every
    /// turn's pre-admission wait. `drive` renders it via `readiness()`.
    pub(in super::super) readiness_tx: tokio::sync::watch::Sender<crate::tui_host::HostReadiness>,
    /// 1C: the canonical repository scope this host's turns run against.
    /// `None` is a valid no-repo state (auth/model/help still work); a
    /// scoped turn requires a selection. Set once from the launch cwd
    /// when it resolves, thereafter only by `/repo`.
    pub(in super::super) selected_repository: std::sync::Mutex<Option<SelectedRepository>>,
    /// Captured launch root for explicitly requested direct mode only.
    pub(in super::super) launch_workspace: Option<String>,
    /// Why no repository is selected at startup (resolution failure or
    /// unenrolled cwd), so `/repo` can report the real reason.
    pub(in super::super) repository_notice: std::sync::Mutex<Option<String>>,
    /// Root session id -> selected repository root, for sessions this
    /// host created or observed. Backs resume only until the durable
    /// session row is readable — `session_snapshot` is authoritative.
    pub(in super::super) session_roots: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// 1E: validated `/effort` selection awaiting commit at the next
    /// turn's admission (session-create body). Cleared when consumed.
    pub(in super::super) selected_effort: std::sync::Mutex<Option<String>>,
    /// Route state as last committed by the authority (update_route
    /// response or session-create admission). Pending selections never
    /// write here — `pending_route` carries them until commit.
    pub(in super::super) committed_route_state: std::sync::Mutex<crate::tui_host::CommittedRoute>,
    /// The provider half of the committed route tuple. `CommittedRoute`
    /// (the shared trait projection) carries only model+effort, so the
    /// provider the authority committed is tracked here — pairing the
    /// committed model with the turn model's provider would silently
    /// mislabel a route switch.
    pub(in super::super) committed_provider: std::sync::Mutex<Option<String>>,
    /// A route selection made with no durable session bound (no-repo
    /// mode): (model_id, provider_id, effort). Committed at the next
    /// turn's admission; rendered as `pending` until then.
    pub(in super::super) pending_route: std::sync::Mutex<Option<(String, String, Option<String>)>>,
    /// One-shot picker request from a bare `/model`, `/effort`, or
    /// `/repo` command; the drive loop consumes it via
    /// `take_picker_request`.
    pub(in super::super) picker_request: std::sync::Mutex<Option<crate::tui_host::PickerRequest>>,
    /// R41: the startup gates (provider screen, model picker, Home),
    /// kept in priority order (providers, model, Home). The drive loop
    /// takes them one at a time through `take_startup_picker`, so the
    /// gates that do not win the first slot are queued, never dropped.
    pub(in super::super) startup_pickers: std::sync::Mutex<Vec<crate::tui_host::PickerRequest>>,
    /// Command output queued for the renderer (`poll_timeline_events`
    /// drains it into `DaemonEvent::System` transcript entries). This is
    /// the render-owner path for command/help/picker text: nothing is
    /// printed around raw mode while the viewport is active. Bounded —
    /// a flood of stale output is dropped rather than grown forever.
    pub(in super::super) host_events: std::sync::Arc<
        std::sync::Mutex<
            std::collections::VecDeque<rightkit_terminal_ui::transcript::timeline::DaemonEvent>,
        >,
    >,
    /// Vendor-CLI conversation ids captured from each turn's
    /// `SessionStarted` event, keyed `"{provider_id}:{session_id}"` so a
    /// later turn on the same session resumes with `--resume` (Claude)
    /// or `--conversation` (agy). In-memory only — a restarted TUI opens
    /// a fresh vendor conversation; the host transcript remains the
    /// durable continuity surface.
    pub(in super::super) vendor_conversations:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
    /// The live session permission mode: the launch flag's mode, then
    /// `/ask` `/accept-edits` `/auto` `/yolo` and Shift+Tab. Every turn's
    /// `RunArgs.permission_mode` is read from here; the engine adopts it
    /// at the start of the turn. Workspace trust is evaluated separately,
    /// so `Bypass` never overrides a `Locked` workspace.
    pub(in super::super) permission_mode: std::sync::Mutex<rightkit_agent_policy::PermissionMode>,
    /// Cached goal projection for the footer; refreshed through the canonical session API.
    pub(in super::super) goal_chip: std::sync::Mutex<Option<String>>,
    /// `/warm` of the chat in view, read from its session row with the nav.
    pub(in super::super) keeps_warm: std::sync::atomic::AtomicBool,
    pub(in super::super) followup_prompt: std::sync::Mutex<Option<String>>,
}

impl EngineTurnHost {
    /// A070: the live inline background shell `id` (the PTY process the
    /// TUI attaches to), searched across this host's live sessions.
    pub(in super::super) fn live_pty_shell(
        &self,
        id: &str,
    ) -> Result<std::sync::Arc<rightkit_agent_coding_tools::background_shell::BgShell>, String>
    {
        let Some(super::super::SessionExecutionHost::Inline(host)) =
            super::super::SessionExecutionHost::select_if_ready()
        else {
            return Err("Interactive PTY control is unavailable for this host".into());
        };
        let sessions = host
            .state
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for live in sessions.values() {
            let shells = live
                .background_shells
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(shell) = shells.get(id) {
                return Ok(shell.clone());
            }
        }
        Err(format!("No live shell {id} is attached to this host"))
    }

    /// Map the view's placeholder `"local"` session to the active turn's
    /// real session (as approvals do); any other id passes through.
    pub(in super::super) fn resolve_turn_session(&self, session_id: &str) -> String {
        if session_id != "local" {
            return session_id.to_string();
        }
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        control
            .and_then(|control| control.host.get().map(|(_, id)| id.clone()))
            .unwrap_or_else(|| session_id.to_string())
    }

    /// The session the TUI is currently viewing (rewind target).
    pub(in super::super) fn rewind_session_id(&self) -> String {
        let id = self
            .active_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if id.is_empty() {
            self.session_id.clone()
        } else {
            id.clone()
        }
    }

    pub(in super::super) fn new(
        session_id: String,
        provider: String,
        plain_output: bool,
        reduced_motion: bool,
    ) -> Self {
        let turn_model = rightkit_agent_orchestration::coding::SessionTurnModel::new(
            session_id.clone(),
            provider.clone(),
            "",
        );
        let (readiness_tx, _) =
            tokio::sync::watch::channel(crate::tui_host::HostReadiness::StartingContext);
        // 1C: launch-cwd scope seeds the selection only when the
        // canonical repository scope resolves; otherwise the host starts
        // with no repository and reports why through `/repo`.
        let (selected_repository, repository_notice) = match resolve_launch_repository() {
            Ok(scope) => (scope, None),
            Err(reason) => (None, Some(reason)),
        };
        let mut session_roots = std::collections::HashMap::new();
        if let Some(scope) = selected_repository.as_ref() {
            session_roots.insert(session_id.clone(), scope.root.clone());
        }
        Self {
            session_id,
            provider,
            plain_output,
            reduced_motion,
            turn_model: std::sync::Mutex::new(turn_model),
            input_pause_handle: std::sync::Mutex::new(None),
            input_drain_pending: std::sync::atomic::AtomicBool::new(false),
            daemon: std::sync::Mutex::new(None),
            service_context_reason: std::sync::Arc::new(std::sync::Mutex::new(None)),
            service_context_host: std::sync::Arc::new(std::sync::Mutex::new(None)),
            stream_endpoint: std::sync::Mutex::new(None),
            active_session_id: std::sync::Mutex::new(String::new()),
            turn_cancellation: std::sync::Mutex::new(None),
            agent_turn: std::sync::Mutex::new(None),
            live_pending: std::sync::Mutex::new(Vec::new()),
            viewed_cursors: std::sync::Mutex::new(std::collections::HashMap::new()),
            timeline_cursors: std::sync::Mutex::new(std::collections::HashMap::new()),
            resume_floor: std::sync::Mutex::new(None),
            timeline_poll_backoff: std::sync::Mutex::new(TimelinePollBackoff::default()),
            readiness_tx,
            selected_repository: std::sync::Mutex::new(selected_repository),
            launch_workspace: std::env::current_dir()
                .ok()
                .and_then(|root| root.canonicalize().ok())
                .map(|root| root.to_string_lossy().into_owned()),
            repository_notice: std::sync::Mutex::new(repository_notice),
            session_roots: std::sync::Mutex::new(session_roots),
            selected_effort: std::sync::Mutex::new(None),
            pending_command_turn: std::sync::Mutex::new(None),
            committed_route_state: std::sync::Mutex::new(crate::tui_host::CommittedRoute::default()),
            committed_provider: std::sync::Mutex::new(None),
            pending_route: std::sync::Mutex::new(None),
            // D14: start in the launch directory. Only a launch outside any
            // project (home folder or a filesystem root) opens project/chat
            // Home first; all projects stay one Ctrl+B / `/projects` away.
            picker_request: std::sync::Mutex::new(None),
            startup_pickers: std::sync::Mutex::new(
                launch_needs_project_home()
                    .then_some(crate::tui_host::PickerRequest::Home)
                    .into_iter()
                    .collect(),
            ),
            host_events: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::VecDeque::new(),
            )),
            vendor_conversations: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            permission_mode: std::sync::Mutex::new(rightkit_agent_policy::PermissionMode::Ask),
            goal_chip: std::sync::Mutex::new(None),
            keeps_warm: std::sync::atomic::AtomicBool::new(false),
            followup_prompt: std::sync::Mutex::new(None),
        }
    }

    pub(in super::super) fn current_permission_mode(
        &self,
    ) -> rightkit_agent_policy::PermissionMode {
        *self
            .permission_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Queue a startup gate. Priority when several are due: the provider
    /// screen, then the model picker, then Home. A gate already queued is
    /// not queued twice.
    pub(in super::super) fn queue_startup_picker(&self, request: crate::tui_host::PickerRequest) {
        use crate::tui_host::PickerRequest;
        let rank = |request: &PickerRequest| match request {
            PickerRequest::Providers | PickerRequest::FirstRun => 0,
            PickerRequest::Model => 1,
            PickerRequest::Home => 2,
            _ => 3,
        };
        let mut queue = self
            .startup_pickers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if queue.contains(&request) {
            return;
        }
        let at = queue
            .iter()
            .position(|queued| rank(queued) > rank(&request))
            .unwrap_or(queue.len());
        queue.insert(at, request);
    }

    pub(crate) fn drop_startup_picker(&self, request: &crate::tui_host::PickerRequest) {
        self.startup_pickers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|queued| queued != request);
    }

    pub(in super::super) fn store_permission_mode(
        &self,
        mode: rightkit_agent_policy::PermissionMode,
    ) {
        *self
            .permission_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = mode;
    }

    /// Queue a renderer-owned transcript event. Bounded: once the queue
    /// hits the cap the oldest entries are dropped — they are display
    /// copies of command output, and a wedged poll must not let this
    /// grow without bound. One command's output is enqueued a line per
    /// event with no drain in between, so the cap sits far above any
    /// single report (git diff output alone is capped at 100 KB).
    pub(in super::super) fn push_host_event(
        &self,
        event: rightkit_terminal_ui::transcript::timeline::DaemonEvent,
    ) {
        const HOST_EVENT_CAP: usize = 65_536;
        let mut queue = self.host_events.lock().unwrap();
        if queue.len() >= HOST_EVENT_CAP {
            queue.pop_front();
        }
        queue.push_back(event);
    }

    /// Queue free-form command/help/picker text for the transcript. The
    /// text travels inside `System` events whose `message` is the
    /// display payload; the renderer projects them verbatim.
    /// Start on an explicit model (the remembered selection), or with none:
    /// then the model picker opens at launch and turns wait for a choice.
    pub(in super::super) fn seed_initial_model(&self, model: &str) {
        let model = model.trim();
        if model.is_empty() {
            self.queue_startup_picker(crate::tui_host::PickerRequest::Model);
            return;
        }
        *self.turn_model.lock().unwrap_or_else(|e| e.into_inner()) =
            rightkit_agent_orchestration::coding::SessionTurnModel::new(
                self.session_id.clone(),
                self.provider.clone(),
                model,
            );
        {
            let mut committed = self
                .committed_route_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            committed.model = Some(model.to_string());
            // The footer reads `model · effort`; start on the remembered
            // or configured effort instead of leaving it blank.
            if committed.effort.is_none() {
                committed.effort = super::super::launch_effort();
            }
        }
        *self
            .committed_provider
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(self.provider.clone());
    }

    /// The effort of the turn being admitted: a pending `/effort` choice is committed to this chat and used up, so it
    /// reaches no other chat; later turns repeat the committed one.
    pub(in super::super) fn admit_effort(&self) -> Option<String> {
        let selected = self
            .selected_effort
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let mut committed = self
            .committed_route_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if selected.is_some() {
            committed.effort = selected;
        }
        committed.effort.clone()
    }

    /// The folder the active session's turns run in: the selected
    /// canonical repository, else (D18: unscoped session, context
    /// unavailable) the root recorded for the active session when it is
    /// a real project folder, else the launch folder — never home or a
    /// filesystem root.
    pub(in super::super) fn active_workspace_root(&self) -> Option<String> {
        let selected = self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|scope| scope.root.clone());
        if selected.is_some() {
            return selected;
        }
        let active = {
            let id = self
                .active_session_id
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if id.is_empty() {
                self.session_id.clone()
            } else {
                id.clone()
            }
        };
        let recorded = self
            .session_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&active)
            .cloned()
            .filter(|root| is_workspace_candidate(std::path::Path::new(root)));
        turn_workspace(recorded, self.launch_workspace.clone())
    }

    pub(in super::super) fn set_initial_workspace(&self, workspace: &str) -> Result<(), String> {
        let path = std::path::PathBuf::from(workspace);
        let scope = match resolve_repository(&path) {
            Ok(Some(scope)) => scope,
            // D18: opening a chat (`--resume`, `--continue`, `--workspace`) never depends on the
            // folder's Membrane registry entry. A folder with none, or a registry that cannot be
            // read, runs the chat there visibly degraded ("context off" with the reason), exactly
            // as a launch in such a folder does; only a folder that is no workspace is refused.
            unscoped => {
                let reason = match unscoped {
                    Err(error) => format!("the repository registry is unavailable: {error}"),
                    _ => "this folder has no Membrane registry entry".to_string(),
                };
                if !is_workspace_candidate(&path) {
                    return Err(format!("workspace {workspace} cannot be opened ({reason})"));
                }
                let root = path
                    .canonicalize()
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned();
                self.session_roots
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(self.session_id.clone(), root.clone());
                *self
                    .repository_notice
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = Some(reason.clone());
                self.push_host_event(rightkit_terminal_ui::transcript::timeline::DaemonEvent::System {
                    text: format!(
                        "! context off \u{b7} {reason} \u{b7} this chat runs in {root} without memory or a repository map"
                    ),
                });
                return Ok(());
            }
        };
        *self
            .selected_repository
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(scope.clone());
        self.session_roots
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(self.session_id.clone(), scope.root);
        Ok(())
    }

    /// True when no model has been chosen yet (nothing remembered, nothing
    /// picked this session, nothing pending).
    pub(in super::super) fn no_model_selected(&self) -> bool {
        let pending = self
            .pending_route
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|(model, _, _)| !model.is_empty());
        !pending
            && self
                .turn_model
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .model_id()
                .is_empty()
    }

    pub(in super::super) fn enqueue_text(&self, text: &str) {
        for line in text.lines() {
            self.push_host_event(
                rightkit_terminal_ui::transcript::timeline::DaemonEvent::System {
                    text: line.to_string(),
                },
            );
        }
    }

    /// `/repo` handler. Bare lists enrolled repository roots (picker
    /// projection — the donor `PickerRequest::Repository` list replaces
    /// the rendering when the parent trait lands, not the selection
    /// contract); `<n>` selects a listed root; `<path>` canonicalizes
    /// through the registry resolver. A scope change first materializes
    /// a FRESH durable root session for the new repository via the host
    /// `ensure_session` authority — prior session history and tool
    /// authority are never retargeted — and is rejected while work is
    /// admitted or an approval is pending.
    pub(in super::super) async fn execute_repo_command(&self, rest: &str) {
        let arg = rest.trim();
        let current_root = self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|scope| scope.root.clone());
        if arg.is_empty() {
            // Bare `/repo` asks the surface to open the real list picker
            // over `repository_catalog()`; the renderer handles the
            // empty-catalog notice, so no text menu is printed while
            // the viewport is active.
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(crate::tui_host::PickerRequest::Repository);
            return;
        }
        // Reject scope change while work is admitted or an approval is
        // pending: the live turn's cancellation control is still unsettled.
        let busy = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|control| control.require_settled().is_err())
            .unwrap_or(false);
        if busy {
            self.enqueue_text("Cannot switch repository while a turn or approval is in progress.");
            return;
        }
        // `<n>` selects an enrolled root from the picker projection.
        let arg_owned;
        let arg = if let Ok(index) = arg.parse::<usize>() {
            let roots: Vec<_> = crate::tui_host::TurnHost::repository_catalog(self)
                .into_iter()
                .map(|(root, _)| root)
                .collect();
            match index.checked_sub(1).and_then(|i| roots.get(i).cloned()) {
                Some(root) => {
                    arg_owned = root;
                    arg_owned.as_str()
                }
                None => {
                    self.enqueue_text(&format!("No repository #{index} in the list."));
                    return;
                }
            }
        } else {
            arg
        };
        match self.select_repository_root(arg).await {
            Ok(scope) => {
                if current_root.as_deref() == Some(scope.root.as_str()) {
                    self.enqueue_text(&format!("Repository already selected: {}", scope.root));
                } else {
                    self.enqueue_text(&format!(
                        "Repository selected: {} (new session for this root)",
                        scope.root
                    ));
                }
            }
            Err(reason) => self.enqueue_text(&reason),
        }
    }

    /// Shared repository-selection semantics for `/repo <path>` now and
    /// the parent-added `TurnHost::select_repository` callback later:
    /// resolve the canonical scope, materialize a fresh durable root
    /// session under it through `ensure_session`, and only then point
    /// this host at the new session. On failure nothing retargets.
    pub(in super::super) async fn select_repository_root(
        &self,
        path_arg: &str,
    ) -> Result<SelectedRepository, String> {
        let scope = resolve_repository_selection(path_arg)?;
        let current_root = self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|scope| scope.root.clone());
        if current_root.as_deref() == Some(scope.root.as_str()) {
            return Ok(scope);
        }
        self.start_session_in_scope(scope)
            .await
            .map(|(scope, _)| scope)
    }

    /// Create a fresh durable root session under `scope` and retarget
    /// this host at it; shared by `/repo` and `/new`.
    pub(in super::super) async fn start_session_in_scope(
        &self,
        scope: SelectedRepository,
    ) -> Result<(SelectedRepository, String), String> {
        let id = self
            .start_session_at_root(scope.root.clone(), Some(scope.clone()))
            .await?;
        Ok((scope, id))
    }

    /// Start a fresh durable root session at `root`. `scope` is the
    /// enrolled repository when one exists; `None` (D18: context
    /// unavailable) starts an unscoped session in that folder and never
    /// invents a repository identity locally.
    pub(in super::super) async fn start_session_at_root(
        &self,
        root: String,
        scope: Option<SelectedRepository>,
    ) -> Result<String, String> {
        // Fresh durable root session — a uuid_v7 id survives process
        // restarts without colliding with a counter that reset.
        let next_session = format!("s-{}", rightkit_agent_engine_protocol::uuid_v7());
        // A pending no-repo route selection must ride THIS session's
        // create body through the canonical `ensure_session` authority —
        // the durable row is written now, so the pending tuple is merged
        // in here rather than left for spawn-time consumption, where it
        // could diverge from the row that was just persisted.
        let (provider, model, effort) = self.next_repository_route();
        // A preset applied since the last new chat gives this chat its tools and prompt.
        bind_pending_preset_parts(&next_session);
        ensure_root_session(
            &next_session,
            &root,
            &provider,
            model.as_deref(),
            effort.clone(),
        )
        .await?;
        // Local state commits only after the durable row exists with
        // the merged route — pending state is consumed, and the turn
        // model is rebuilt to attribute the route the row carries.
        *self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = scope;
        *self
            .active_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = next_session.clone();
        self.session_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(next_session.clone(), root.clone());
        *self.turn_model.lock().unwrap_or_else(|e| e.into_inner()) =
            rightkit_agent_orchestration::coding::SessionTurnModel::new(
                next_session.clone(),
                provider.clone(),
                model.clone().unwrap_or_default(),
            );
        {
            let mut committed = self
                .committed_route_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            committed.model = model;
            if effort.is_some() {
                committed.effort = effort;
            }
        }
        *self
            .committed_provider
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(provider);
        *self.pending_route.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(next_session)
    }

    /// The session id every session-scoped operation targets: the active
    /// session when set, else this host's launch session.
    /// `/preset [name]`. Bare lists the presets of the user and (trusted) project. A name
    /// applies the preset: model and effort go through the same route path as the pickers,
    /// the permission mode through the one Shift+Tab sets, and the tool filter and prompt wait
    /// for the next new chat (see `PresetChatParts`).
    pub(in super::super) async fn execute_preset_command(&self, rest: &str) {
        use crate::tui_host::TurnHost as _;
        let workspace = self
            .active_workspace_root()
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let presets = match rightkit_agent_config::presets::load_presets(&workspace) {
            Ok(presets) => presets,
            Err(error) => {
                self.enqueue_text(&error);
                return;
            }
        };
        let name = rest.trim();
        if name.is_empty() {
            if presets.is_empty() {
                self.enqueue_text(&format!(
                    "No presets. Define [preset.<name>] in presets.toml in the {app} state folder, or in {state}/presets.toml of a trusted workspace.",
                    app = rightkit_agent_config::app_name(),
                    state = rightkit_agent_config::state_dir_name()
                ));
                return;
            }
            let mut text = String::from("Presets:");
            for (key, preset) in &presets {
                let mut parts = Vec::new();
                if let Some(model) = preset.model.as_deref() {
                    parts.push(format!("model {model}"));
                }
                if let Some(effort) = preset.effort.as_deref() {
                    parts.push(format!("effort {effort}"));
                }
                if let Some(mode) = preset.permission_mode.as_deref() {
                    parts.push(format!("mode {mode}"));
                }
                if !preset.tools.is_empty() {
                    parts.push(format!("tools {}", preset.tools.join(",")));
                }
                if preset.system_prompt.is_some() {
                    parts.push("prompt".to_string());
                }
                text.push_str(&format!("\n  {key}  {}", parts.join(" · ")));
            }
            text.push_str("\nApply one with /preset <name>.");
            self.enqueue_text(&text);
            return;
        }
        let preset = match rightkit_agent_config::presets::resolve_preset(&presets, name) {
            Ok(preset) => preset,
            Err(error) => {
                self.enqueue_text(&error);
                return;
            }
        };
        // Check everything before changing anything.
        let mode = match preset.permission_mode.as_deref() {
            Some(text) => match preset_permission_mode(text) {
                Some(mode) => Some(mode),
                None => {
                    self.enqueue_text(&format!(
                        "Preset {name} names an unknown permission mode `{text}`."
                    ));
                    return;
                }
            },
            None => None,
        };
        if let Err(error) = super::super::resolve_cli_tool_filters_with_mcp(
            None,
            preset.tools.clone(),
            preset.exclude_tools.clone(),
            preset.no_mcp,
        ) {
            self.enqueue_text(&format!("Preset {name}: {error}"));
            return;
        }
        let mut applied: Vec<String> = Vec::new();
        if let Some(model) = preset.model.as_deref() {
            let catalog = self.current_route_catalog().await;
            let requested = match preset.provider.as_deref() {
                Some(provider) if !model.contains(ROUTE_SELECTION_SEP) && !model.contains('/') => {
                    format!("{provider}{ROUTE_SELECTION_SEP}{model}")
                }
                _ => model.to_string(),
            };
            let selection = match resolve_launch_selection(&catalog, &requested) {
                Ok(selection) => selection,
                Err(reason) => {
                    self.enqueue_text(&format!("Preset {name}: {reason}"));
                    return;
                }
            };
            match self
                .select_model(&format!(
                    "{}{ROUTE_SELECTION_SEP}{}",
                    selection.provider, selection.model
                ))
                .await
            {
                Ok(()) => applied.push(format!("model {}", selection.model)),
                Err(reason) => {
                    self.enqueue_text(&format!("Preset {name}: {reason}"));
                    return;
                }
            }
        }
        if let Some(effort) = preset.effort.as_deref() {
            match self.select_effort(effort).await {
                Ok(()) => applied.push(format!("effort {effort}")),
                Err(reason) => {
                    self.enqueue_text(&format!("Preset {name}: effort not applied: {reason}"))
                }
            }
        }
        if let Some(mode) = mode {
            self.store_permission_mode(mode);
            applied.push(format!("mode {}", mode.display_label()));
        }
        let parts = PresetChatParts {
            tools: preset.tools.clone(),
            exclude_tools: preset.exclude_tools.clone(),
            no_mcp: preset.no_mcp,
            system_prompt: preset.system_prompt.clone(),
        };
        let has_parts = !parts.tools.is_empty()
            || !parts.exclude_tools.is_empty()
            || parts.no_mcp
            || parts.system_prompt.is_some();
        *PENDING_PRESET_PARTS
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = has_parts.then_some(parts);
        let mut text = if applied.is_empty() {
            format!("Preset {name} applied.")
        } else {
            format!(
                "Preset {name} applied: {} (from the next turn).",
                applied.join(", ")
            )
        };
        if has_parts {
            text.push_str("\nTools and prompt of this preset apply from the next new chat (/new).");
        }
        self.enqueue_text(&text);
    }

    /// `/side <question>` (`/btw`): one read-only question about this chat, answered by the
    /// live engine on the chat's own request prefix (`POST /sessions/{id}/side-question`) and
    /// queued for this view. Nothing is written: no transcript entry, no tool call is run, no
    /// fork, and the workspace and session store are unchanged.
    pub(in super::super) async fn execute_side_command(&self, rest: &str) {
        let question = rest.trim();
        if question.is_empty() {
            self.enqueue_text("usage: /side <question>");
            return;
        }
        let session_id = self.current_session_id();
        let provider = self
            .turn_model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .provider_id()
            .to_string();
        if rightkit_agents::driver_host::vendor_cli::VendorCli::from_provider_id(&provider)
            .is_some()
        {
            self.enqueue_text("/side is not available on a vendor CLI route.");
            return;
        }
        let host = match super::super::SessionExecutionHost::select().await {
            Ok(host) => host,
            Err(reason) => {
                self.enqueue_text(&format!("/side: {reason}"));
                return;
            }
        };
        // The engine answers on this chat's own request prefix and writes nothing back: no
        // transcript entry, no tool call, no fork, no workspace or session-store change.
        self.enqueue_text(
            "Side question asked. The answer shows here and is not added to this chat.",
        );
        let events = std::sync::Arc::clone(&self.host_events);
        let question = question.to_string();
        tokio::spawn(async move {
            let text = match host.side_question(&session_id, &question).await {
                Ok(answer) => {
                    format!("Side answer (not added to this chat):\n{}", answer.trim())
                }
                Err(reason) => format!("Side answer: none ({reason})."),
            };
            if let Ok(mut queue) = events.lock() {
                for line in text.lines() {
                    queue.push_back(
                        rightkit_terminal_ui::transcript::timeline::DaemonEvent::System {
                            text: line.to_string(),
                        },
                    );
                }
            }
        });
    }

    pub(in super::super) fn current_session_id(&self) -> String {
        let id = self
            .active_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if id.is_empty() {
            self.session_id.clone()
        } else {
            id
        }
    }

    /// The provider a catalog model id belongs to, per the shared
    /// catalog projection. `Some` only when exactly ONE selectable
    /// route offers the model — a same-named model under distinct
    /// providers is `None` (callers turn that into "unknown", never a
    /// guessed provider).
    pub(in super::super) fn provider_for_model(
        catalog: &[CatalogRoute],
        model_id: &str,
    ) -> Option<String> {
        unique_route_provider(catalog, model_id)
    }

    /// The committed route's provider, exactly as the authority
    /// committed it — never the turn model's provider, which can still
    /// hold the PREVIOUS route after a switch.
    pub(in super::super) fn committed_provider_id(&self) -> String {
        self.committed_provider
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .or_else(|| {
                let provider = self
                    .turn_model
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .provider_id()
                    .to_string();
                (!provider.is_empty()).then_some(provider)
            })
            .unwrap_or_else(|| self.provider.clone())
    }

    /// A new repository inherits the committed next-turn choice, including
    /// a model switch not yet consumed by prompt admission.
    pub(in super::super) fn next_repository_route(
        &self,
    ) -> (String, Option<String>, Option<String>) {
        let (pending_model, pending_provider, pending_effort) = self
            .pending_route
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_default();
        let committed = crate::tui_host::TurnHost::committed_route(self);
        let provider = if pending_provider.is_empty() {
            self.committed_provider_id()
        } else {
            pending_provider
        };
        let model = if pending_model.is_empty() {
            committed.model
        } else {
            Some(pending_model)
        };
        (provider, model, pending_effort.or(committed.effort))
    }

    /// The shared route catalog as this session sees it: live broker
    /// status plus this host's authority pins (committed route state
    /// with the turn model's bound route as fallback, and the
    /// session-configured provider/model default). Every model surface
    /// — picker, `/model <n>`, `/model <id>`, select_* — projects from
    /// this one build, so numbering and resolution never disagree.
    pub(in super::super) async fn current_route_catalog(&self) -> Vec<CatalogRoute> {
        let (committed_model, committed_provider) = {
            let committed = crate::tui_host::TurnHost::committed_route(self);
            (committed.model, self.committed_provider_id())
        };
        let configured_model = {
            let config = super::super::load_current_merged_config();
            let m = config.model.default_model.trim().to_string();
            (!m.is_empty()).then_some(m)
        };
        route_catalog(
            committed_model
                .as_deref()
                .map(|m| (m, committed_provider.as_str())),
            configured_model
                .as_deref()
                .map(|m| (m, self.provider.as_str())),
        )
        .await
    }

    /// Apply one model+effort pair through the canonical route authority
    /// — a single `update_route` (session PATCH), never two sequential
    /// commits. With no selected repository there is no durable session
    /// to patch: the selection is held as an explicit pending route that
    /// the next admitted turn's session-create body commits, and this
    /// returns Ok with the pending marker set — never a false "set".
    pub(in super::super) async fn apply_route_selection(
        &self,
        model_id: &str,
        provider_id: Option<&str>,
        effort_id: Option<&str>,
    ) -> Result<(), String> {
        self.apply_route_selection_inner(model_id, provider_id, effort_id)
            .await?;
        // Every selection path (picker, `/model <id>`, route) lands here:
        // remember the explicit choice for the next launch. A failed
        // write is surfaced but does not undo the live selection.
        let provider = provider_id
            .filter(|p| !p.is_empty())
            .unwrap_or(&self.provider);
        let committed_effort = crate::tui_host::TurnHost::committed_route(self).effort;
        if let Err(error) = super::super::save_model_selection_with_effort(
            provider,
            model_id,
            effort_id.or(committed_effort.as_deref()),
        ) {
            self.enqueue_text(&format!("Could not remember model selection: {error}"));
        }
        Ok(())
    }

    pub(in super::super) async fn apply_route_selection_inner(
        &self,
        model_id: &str,
        provider_id: Option<&str>,
        effort_id: Option<&str>,
    ) -> Result<(), String> {
        if let Some(provider) = provider_id.filter(|provider| {
            rightkit_agents::driver_host::vendor_cli::VendorCli::from_provider_id(provider)
                .is_some()
        }) {
            if self
                .turn_cancellation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|control| control.require_settled().is_err())
            {
                return Err(
                    "Cannot switch provider while a turn or approval is in progress.".into(),
                );
            }
            // The vendor launch consumes this route, not ProviderLlmClient.
            // Keep the explicit TUI selection in its existing durable model
            // store; never manufacture a native API route for a vendor CLI.
            let mut committed = self
                .committed_route_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            committed.model = Some(model_id.to_string());
            if let Some(effort) = effort_id {
                committed.effort = Some(effort.to_string());
            }
            drop(committed);
            *self
                .committed_provider
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(provider.to_string());
            self.turn_model
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .request_switch_for_next_turn(
                    provider.to_string(),
                    model_id.to_string(),
                    rightkit_agent_orchestration::coding::PrefixChangeReason::UserRequestedSwitch,
                );
            *self.pending_route.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return Ok(());
        }
        let session_id = self.current_session_id();
        let selected_root = self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|scope| scope.root.clone());
        // With no selected repository the pick can only be parked for the
        // next admission, unless the chat already runs: then it goes to the
        // running session like any other pick, or the next request would
        // still use the route the chat was created with.
        let host = match &selected_root {
            Some(_) => Some(super::super::SessionExecutionHost::select().await?),
            None => match super::super::SessionExecutionHost::for_session_ops().await {
                Ok(host)
                    if host
                        .session_snapshot(&session_id)
                        .await
                        .ok()
                        .flatten()
                        .is_some() =>
                {
                    Some(host)
                }
                _ => None,
            },
        };
        let Some(host) = host else {
            let mut pending = self.pending_route.lock().unwrap_or_else(|e| e.into_inner());
            *pending = Some(merge_pending_route(
                pending.take(),
                Some(model_id.to_string()),
                provider_id.filter(|p| !p.is_empty()).map(str::to_string),
                effort_id.map(str::to_string),
            ));
            return Ok(());
        };
        // Ensure the canonical root session exists before patching it —
        // a fresh TUI session has no durable row until first admission.
        if let Some(workspace_root) = &selected_root {
            ensure_root_session(
                &session_id,
                workspace_root,
                provider_id.unwrap_or(""),
                Some(model_id),
                effort_id.map(str::to_string),
            )
            .await?;
        }
        let snapshot = host
            .update_route(
                &session_id,
                model_id,
                provider_id.filter(|p| !p.is_empty()),
                effort_id,
            )
            .await
            .map_err(|error| {
                if error.contains("409") {
                    "The chat is still answering. Pick again when the reply has finished."
                        .to_string()
                } else {
                    error
                }
            })?;
        // Local state moves only AFTER the committed response landed.
        {
            let mut committed = self
                .committed_route_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            committed.model = Some(model_id.to_string());
            if let Some(effort) = effort_id {
                committed.effort = Some(effort.to_string());
            } else if let Some(effort) = snapshot
                .get("effort")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
            {
                committed.effort = Some(effort);
            }
        }
        // The committed provider half: the explicit provider when one
        // was sent, else the committed durable row's `providerId`. A
        // provider-free (effort-only) update keeps the existing pair.
        let committed_provider = provider_id
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .or_else(|| {
                snapshot
                    .get("providerId")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            });
        if committed_provider.is_some() {
            *self
                .committed_provider
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = committed_provider;
        }
        let mut model = self.turn_model.lock().unwrap_or_else(|e| e.into_inner());
        model.request_switch_for_next_turn(
            provider_id.unwrap_or(&self.provider).to_string(),
            model_id.to_string(),
            rightkit_agent_orchestration::coding::PrefixChangeReason::UserRequestedSwitch,
        );
        *self.pending_route.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    /// Kick off InlineHost's context warm-up as its own background task
    /// and return immediately -- called once, right after the TUI
    /// starts (KRN defect #4), so the slow native connect (which can
    /// block for minutes on a cold worker) runs off the first turn's
    /// critical path. A no-op under explicit ServiceHost selection,
    /// which owns no such InlineHost lifecycle.
    pub(in super::super) fn spawn_context_warmup(&self) {
        if crate::main_runtime::service_host_explicitly_selected() {
            let _ = self
                .readiness_tx
                .send_replace(crate::tui_host::HostReadiness::Ready);
            let cached = self.service_context_reason.clone();
            let cached_host = self.service_context_host.clone();
            tokio::spawn(async move {
                if let Some((base_url, token)) =
                    crate::cli_presence::resolve_daemon_or_autostart().await
                {
                    let client = super::super::DaemonSessionClient::new(base_url, token);
                    if let Ok((reason, context_host)) = client.context_reason_and_host().await {
                        if let (Some(reason), Ok(mut slot)) = (reason, cached.lock()) {
                            *slot = Some(reason);
                        }
                        if let Ok(mut slot) = cached_host.lock() {
                            *slot = context_host;
                        }
                    }
                    // R26: the daemon starts and stops hosting while this app runs, so the
                    // footer's host is read again. Only a host that takes part asks.
                    while crate::host_options::membrane_resident_host() {
                        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                        if let Some(context_host) = client.context_host().await {
                            if let Ok(mut slot) = cached_host.lock() {
                                *slot = Some(context_host);
                            }
                        }
                    }
                }
            });
            return;
        }
        let readiness_tx = self.readiness_tx.clone();
        tokio::spawn(async move {
            let _ = ensure_inline_context_ready(&readiness_tx).await;
        });
    }

    /// Resolve the feed connection only after explicit ServiceHost selection.
    /// Every feed consumer passes this gate, including startup navigation,
    /// maintenance, commands and history. Hold no lock across an await.
    pub(in super::super) async fn daemon_client(
        &self,
    ) -> Result<std::sync::Arc<super::super::DaemonSessionClient>, String> {
        if !crate::main_runtime::service_host_explicitly_selected() {
            return Err("daemon feed unavailable for InlineHost".to_string());
        }
        {
            let slot = self.daemon.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(client) = slot.as_ref() {
                return Ok(client.clone());
            }
        }
        let (base_url, token) = crate::cli_presence::resolve_daemon_or_autostart()
            .await
            .ok_or_else(|| "no running daemon found and automatic start failed".to_string())?;
        let client = std::sync::Arc::new(super::super::DaemonSessionClient::new(
            base_url.clone(),
            token.clone(),
        ));
        if let Ok(mut endpoint) = self.stream_endpoint.lock() {
            *endpoint = Some((base_url, token));
        }
        if let Ok(mut slot) = self.daemon.lock() {
            *slot = Some(client.clone());
        }
        Ok(client)
    }

    pub(in super::super) async fn execute_github_sign_in(&self, open_browser: bool) {
        let flow =
            match tokio::task::spawn_blocking(crate::github_signin::begin_device_sign_in).await {
                Ok(Ok(flow)) => flow,
                Ok(Err(error)) => {
                    self.enqueue_text(&format!("GitHub sign-in failed: {error}"));
                    return;
                }
                Err(error) => {
                    self.enqueue_text(&format!("GitHub sign-in failed: {error}"));
                    return;
                }
            };
        let device = flow.authorization();
        let verification_uri = device.verification_uri.clone();
        let user_code = device.user_code.clone();
        self.enqueue_text(&format!(
            "GitHub sign-in: open {verification_uri} & enter code {user_code}. Use `/login github --open` to open browser; approval polling continues in background."
        ));
        if open_browser {
            if let Err(error) = crate::github_signin::open_verification_url(&verification_uri) {
                self.enqueue_text(&error);
            }
        }
        let completion =
            tokio::task::spawn_blocking(move || flow.complete(&crate::github_signin::DeviceWait));
        let events = std::sync::Arc::clone(&self.host_events);
        tokio::spawn(async move {
            let message = match completion.await {
                Ok(Ok(())) => {
                    "GitHub sign-in saved. It will apply to newly started sessions.".to_string()
                }
                Ok(Err(error)) => format!("GitHub sign-in failed: {error}"),
                Err(error) => format!("GitHub sign-in failed: {error}"),
            };
            events
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push_back(
                    rightkit_terminal_ui::transcript::timeline::DaemonEvent::System {
                        text: message,
                    },
                );
        });
    }
}

pub(in super::super) fn elapsed_since_epoch_ns(started_at_ns: u128) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let seconds = now.saturating_sub(started_at_ns) / 1_000_000_000;
    if seconds >= 60 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

pub(in super::super) fn elapsed_since_created(created_at: &str) -> String {
    created_at
        .strip_prefix("unix:")
        .and_then(|value| value.parse::<u64>().ok())
        .map(|start| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_secs());
            let seconds = now.saturating_sub(start);
            if seconds >= 60 {
                format!("{}m {:02}s", seconds / 60, seconds % 60)
            } else {
                format!("{seconds}s")
            }
        })
        .unwrap_or_else(|| "active".into())
}

/// Failure backoff for the service-host timeline poll: 200 ms doubling to
/// 5 s with +/- 25 percent jitter, so daemon discovery runs at most once
/// per window instead of once per tick.
#[derive(Default)]
pub(in super::super) struct TimelinePollBackoff {
    pub(in super::super) failures: u32,
    pub(in super::super) not_before: Option<std::time::Instant>,
}

impl TimelinePollBackoff {
    pub(in super::super) fn note_failure(&mut self) {
        self.failures = self.failures.saturating_add(1);
        let exponent = (self.failures - 1).min(5);
        let base_ms = (200u64 << exponent).min(5_000);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.subsec_nanos());
        // Per-mille offset in -250..=250.
        let offset = i64::from(nanos % 501) - 250;
        let delay_ms = ((base_ms as i64) * (1000 + offset) / 1000).max(0) as u64;
        self.not_before =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(delay_ms));
    }

    pub(in super::super) fn note_success(&mut self) {
        self.failures = 0;
        self.not_before = None;
    }

    pub(in super::super) fn blocked(&self) -> bool {
        self.not_before
            .is_some_and(|not_before| std::time::Instant::now() < not_before)
    }
}

/// Run one slash command through the same dispatch as
/// `TurnHost::execute_command` and return its output only on success.
/// Nothing is printed.
pub(in super::super) async fn engine_host_slash_output(
    host: &EngineTurnHost,
    input: &str,
) -> Option<String> {
    engine_host_slash_output_in(host, input, None).await
}

/// [`engine_host_slash_output`] with the folder the session's turns run
/// in, for a plugin command run before the session is stored.
pub(in super::super) async fn engine_host_slash_output_in(
    host: &EngineTurnHost,
    input: &str,
    workspace_root: Option<&str>,
) -> Option<String> {
    let active: Option<String> = Some({
        let id = host
            .active_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if id.is_empty() {
            host.session_id.clone()
        } else {
            id.clone()
        }
    });
    let result = if crate::main_runtime::service_host_explicitly_selected() {
        match host.daemon_client().await {
            Ok(client) => {
                client
                    .execute_slash_in(input, active.as_deref(), workspace_root)
                    .await
            }
            Err(reason) => Err(reason),
        }
    } else {
        match super::super::SessionExecutionHost::select().await {
            Ok(selected) => {
                selected
                    .execute_command_in(input, active.as_deref(), workspace_root)
                    .await
            }
            Err(reason) => Err(reason),
        }
    };
    match result {
        Ok(result) => {
            if result.get("success").and_then(serde_json::Value::as_bool) == Some(true) {
                result
                    .get("output")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            } else {
                None
            }
        }
        Err(_) => None,
    }
}
