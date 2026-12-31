use super::*;

// ---------------------------------------------------------------------------
// CR-18 (mechanism 3-1): the post-call envelope meter.
//
// `UsageAccount::context_tokens` is a running local estimate of the last
// call's input buckets; the provider reports context occupancy across the
// input token kinds (prompt, cache_read, cache_creation; completion is
// output and excluded, audit C8 -- see
// `PostCallEnvelope::context_tokens`). Triggering compaction off that
// estimate therefore drifts from the very meter that produces the pressure.
// This ledger reconstructs the just-completed call's logged envelope by
// differencing the cumulative UsageAccount totals between consecutive step
// boundaries: `auto_compaction_due` runs exactly once per engine-loop
// iteration, immediately after the response's usage is recorded, so each
// nonzero delta IS the just-completed call's logged envelope. Every
// compaction decision (trigger, prefire, escalation target) reads this one
// meter.
//
// Keyed by session id because this fix's file allowlist excludes `engine.rs`
// (same constraint CR-17 solved with the `compaction_coordinator` registry).
#[derive(Default)]
struct EnvelopeLedgerEntry {
    last: crate::compaction_policy::PostCallEnvelope,
    seen_prompt: u64,
    seen_completion: u64,
    seen_reasoning: u64,
    seen_cache_read: u64,
    seen_cache_creation: u64,
}

/// Tier label reported on `sessionCompacted` / failure events. `summary` is
/// tier 2 (pressure-driven structured session-state summary), `overflow` is
/// tier 3 (reactive, after a provider context rejection), `manual` is the
/// user-requested floor. Tier 1 (wire-side tool-output decay) never compacts
/// the transcript and so never emits this event.
pub(crate) fn compaction_tier_label(
    kind: crate::compactor::CompactionCommandKindV1,
) -> &'static str {
    match kind {
        crate::compactor::CompactionCommandKindV1::Manual => "manual",
        crate::compactor::CompactionCommandKindV1::Overflow => "overflow",
        crate::compactor::CompactionCommandKindV1::Automatic
        | crate::compactor::CompactionCommandKindV1::AutomaticRetry => "summary",
    }
}

/// Typed fields of the `compaction_lineage` observation.
pub(crate) fn compaction_lineage_fields(
    session_id: &str,
    command_kind: crate::compactor::CompactionCommandKindV1,
    command_id: &str,
    epoch: u64,
    predecessor_epoch: u64,
    archive_id: Option<&str>,
    segment_count: usize,
) -> HashMap<String, String> {
    HashMap::from([
        ("sessionId".to_string(), session_id.to_string()),
        ("commandId".to_string(), command_id.to_string()),
        (
            "tier".to_string(),
            compaction_tier_label(command_kind).to_string(),
        ),
        ("epoch".to_string(), epoch.to_string()),
        (
            "predecessorEpoch".to_string(),
            predecessor_epoch.to_string(),
        ),
        (
            "archiveId".to_string(),
            archive_id.unwrap_or("").to_string(),
        ),
        ("lineageSegments".to_string(), segment_count.to_string()),
    ])
}

/// How long a compaction waits for an early summary that is still being written
/// (`prefire_once`).
const EARLY_SUMMARY_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

type PrefireTask = (String, tokio::task::JoinHandle<()>);
fn prefire_tasks() -> &'static std::sync::Mutex<HashMap<String, PrefireTask>> {
    static TASKS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, PrefireTask>>> =
        std::sync::OnceLock::new();
    TASKS.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn envelope_ledger() -> &'static std::sync::Mutex<HashMap<String, EnvelopeLedgerEntry>> {
    static LEDGER: std::sync::OnceLock<std::sync::Mutex<HashMap<String, EnvelopeLedgerEntry>>> =
        std::sync::OnceLock::new();
    LEDGER.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Free every piece of per-session compaction state a long-running daemon
/// would otherwise hold forever.
///
/// Several process-wide, session-keyed registries back a session: the
/// coordinator (`compaction_coordinator`, holding an `Arc<Compactor>` so
/// breaker and prefire state survive across attempts), the CR-18 envelope
/// meter above, and the CR-18 pending-retry ledger in `compactor_retry`.
/// Clearing one and not the others still leaks, so **this is the only
/// retirement point** — callers must not reach into the registries
/// individually.
///
/// Takes a bare `session_id` rather than `&SessionEngine` because the caller
/// that matters most does not have an engine: the daemon deletes sessions by
/// id (`api_sessions::lifecycle::delete_session_handler`) long after any
/// engine for them is gone. Before that call site existed, the only callers
/// of the `SessionEngine` method wrapping this were inside the engine crate's
/// own tests, so in production these registries only ever grew — including
/// for sessions the user had explicitly deleted.
///
/// The host calls it when a session leaves memory for any reason: deleted, killed, archived, or
/// put to sleep by the idle sweep, and only once its engine has ended. A session that is only put
/// to sleep must hold no credential, open tunnel or unread inbox message, because those go too;
/// the rest is built again by a resume.
pub fn retire_session_compaction_state(session_id: &str) {
    rightkit_agent_coding_tools::context::retire_cloudflare_credential(session_id);
    rightkit_agent_coding_tools::context::retire_flyio_credential(session_id);
    rightkit_agent_coding_tools::async_inbox::retire_session(session_id);
    // A tunnel stop that fails leaves a public exposure possibly live (#376): record it at error
    // level with the leaked resources instead of discarding the failures.
    let leaked_exposures = rightkit_agent_coding_tools::tunnel::retire_tunnel_session(session_id);
    if !leaked_exposures.is_empty() {
        tracing::error!(
            session_id,
            leaked = ?leaked_exposures,
            "session ended with tunnel exposures that could not be stopped; they may still be live"
        );
    }
    crate::compaction_coordinator::retire_pinned_session(session_id);
    crate::engine::tool_dispatch::retire_session_async_state(session_id);
    crate::compaction_coordinator::retire_session(session_id);
    if let Some((_, task)) = prefire_tasks()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(session_id)
    {
        task.abort();
    }
    envelope_ledger()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(session_id);
    crate::compactor::clear_pending_retry(session_id);
    crate::engine::forget_pending_estimate(session_id);
    rightkit_agent_telemetry::retire_remaining_context_ceiling(session_id);
}

/// Typed meaning of a message arriving while a turn is active. The daemon's
/// current HTTP seam still carries a string, so `parse` is the single boundary
/// that preserves intent instead of allowing control text to become an
/// ordinary user turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InterjectionDirective {
    Steer(String),
    Cancel { reason: Option<String> },
    Reprompt(String),
}

impl InterjectionDirective {
    pub(crate) fn parse(raw: String) -> Self {
        let trimmed = raw.trim();
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(object) = value.as_object() {
                let kind = object
                    .get("kind")
                    .or_else(|| object.get("type"))
                    .or_else(|| object.get("$kind"))
                    .and_then(serde_json::Value::as_str)
                    .map(|kind| kind.to_ascii_lowercase());
                let text = object
                    .get("text")
                    .or_else(|| object.get("content"))
                    .or_else(|| object.get("query"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                match kind.as_deref() {
                    Some("cancel") | Some("stop") | Some("abort") => {
                        return Self::Cancel {
                            reason: object
                                .get("reason")
                                .and_then(serde_json::Value::as_str)
                                .map(ToString::to_string),
                        };
                    }
                    Some("reprompt") | Some("replace") => return Self::Reprompt(text),
                    Some("steer") => return Self::Steer(text),
                    _ => {}
                }
            }
        }

        let lower = trimmed.to_ascii_lowercase();
        if lower == "/cancel" || lower == "/stop" || lower == "/abort" {
            return Self::Cancel { reason: None };
        }
        if lower.starts_with("/reprompt ") || lower.starts_with("/replace ") {
            let payload = trimmed
                .split_once(char::is_whitespace)
                .map_or("", |(_, rest)| rest);
            return Self::Reprompt(payload.trim().to_string());
        }
        Self::Steer(raw)
    }
}

impl SessionEngine {
    /// Register a call that will resolve outside this engine's streaming loop.
    pub fn defer_tool_call(
        &self,
        tool_call_id: impl Into<String>,
    ) -> Result<
        rightkit_agent_coding_tools::deferred_resolution::DeferredToolCall,
        rightkit_agent_coding_tools::deferred_resolution::RegisterError,
    > {
        self.deferred_tool_calls.try_register(tool_call_id)
    }

    /// Resolve a deferred call once, then make its terminal payload available
    /// to a later turn through the same session's async inbox.
    pub fn resolve_deferred_tool_call(
        &self,
        tool_call_id: &str,
        resolution: rightkit_agent_coding_tools::deferred_resolution::DeferredResolution,
    ) -> Result<(), rightkit_agent_coding_tools::deferred_resolution::ResolveError> {
        let payload = serde_json::json!({
            "toolCallId": tool_call_id,
            "isError": resolution.is_error,
            "content": resolution.content.clone(),
            "data": resolution.data.clone(),
        });
        // A receiver may have gone away with an earlier streaming turn while
        // this first, out-of-band completion still needs to reach the inbox.
        // The registry removed its entry either way, so only `NotFound`
        // represents a duplicate or unknown resolver here.
        match self.deferred_tool_calls.resolve(tool_call_id, resolution) {
            Ok(())
            | Err(rightkit_agent_coding_tools::deferred_resolution::ResolveError::AlreadyResolvedOrAbandoned) =>
                {}
            Err(error @ rightkit_agent_coding_tools::deferred_resolution::ResolveError::NotFound) => {
                return Err(error);
            }
        }
        let inbox_message_id = self.async_inbox_producer.push(
            "deferred_tool_resolution",
            format!("Deferred tool call '{tool_call_id}' resolved."),
            Some(payload),
        );
        if let Some(message_id) = inbox_message_id {
            self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
                session_id: self.session_id.clone(),
                seq,
                created_at: now_iso(),
                observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                    id: format!("deferred-tool-resolution-{tool_call_id}"),
                    kind: "deferred_tool_resolution".to_string(),
                    subject: self.session_id.clone(),
                    summary: format!(
                        "Deferred tool call '{tool_call_id}' resolved outside the streaming loop."
                    ),
                    fields: std::collections::HashMap::from([
                        ("toolCallId".to_string(), tool_call_id.to_string()),
                        ("inboxMessageId".to_string(), message_id.to_string()),
                    ]),
                    created_at: now_iso(),
                },
            });
        }
        Ok(())
    }

    /// Queue a session-owned event from a non-streaming platform producer.
    /// Mobile hosts use this for local completion callbacks; the producer
    /// lease rejects callbacks from a retired session lifetime.
    pub fn post_async_inbox_message(
        &self,
        channel: impl Into<String>,
        body: impl Into<String>,
        data: Option<serde_json::Value>,
    ) -> Option<u64> {
        let channel = channel.into();
        let body = body.into();
        let message_id = self
            .async_inbox_producer
            .push(channel.clone(), body.clone(), data);
        if let Some(message_id) = message_id {
            self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
                session_id: self.session_id.clone(),
                seq,
                created_at: now_iso(),
                observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                    id: format!("async-inbox-{message_id}"),
                    kind: "async_inbox_message".to_string(),
                    subject: self.session_id.clone(),
                    summary: body,
                    fields: std::collections::HashMap::from([
                        ("channel".to_string(), channel),
                        ("inboxMessageId".to_string(), message_id.to_string()),
                    ]),
                    created_at: now_iso(),
                },
            });
        }
        message_id
    }

    /// End unresolved deferred calls before dropping this engine instance.
    pub fn retire_runtime_collaboration(&self) {
        self.deferred_tool_calls.abandon_all();
        retire_session_compaction_state(&self.session_id);
    }

    pub fn set_web_search_config(&mut self, config: WebSearchConfig) {
        self.web_search_config = Some(config);
    }

    /// Give this session a key for one exact image-provider route. Callers
    /// must resolve the provider from the bundled image catalog first.
    pub fn set_image_provider_key(
        &mut self,
        provider: impl Into<String>,
        api_key: impl Into<String>,
    ) {
        let provider = provider.into();
        let api_key = api_key.into();
        if !provider.trim().is_empty() && !api_key.trim().is_empty() {
            self.image_provider_keys.insert(provider, api_key);
        }
    }

    pub fn set_cloudflare_config(&mut self, config: rightkit_agent_coding_tools::CloudflareConfig) {
        self.cloudflare_config = Some(config);
    }

    /// Mid-session Cloudflare credential refresh.
    ///
    /// `set_cloudflare_config` above is session-start only: it needs `&mut
    /// self`, which in practice means holding the engine's per-turn lock —
    /// exactly the lock a host wants to avoid blocking on when it refreshes a
    /// near-expiry token mid-turn. This associated function instead writes
    /// straight into the tools crate's session-keyed credential cell
    /// (`rightkit_agent_coding_tools::context::update_cloudflare_credential`), so the
    /// refreshed bearer reaches the NEXT Cloudflare tool call in this session
    /// without waiting for any in-flight call to finish, and without
    /// disturbing that in-flight call's own already-captured credential.
    ///
    /// Takes `session_id` directly (not `&self`/`&mut self`) since the
    /// credential cell it forwards to is keyed by session id and lives
    /// independently of any particular `SessionEngine` instance.
    pub fn update_cloudflare_credential(
        session_id: &str,
        config: rightkit_agent_coding_tools::CloudflareConfig,
    ) {
        rightkit_agent_coding_tools::context::update_cloudflare_credential(session_id, config);
    }

    pub fn set_github_token(&mut self, token: impl Into<String>) {
        self.github_token = Some(token.into());
    }

    /// Give the `advisor` tool its backend. Called by the host only when `[features] advisor` is on
    /// and an advisor model is configured; without it the tool refuses every call.
    pub fn set_advisor_backend(
        &mut self,
        backend: Arc<dyn rightkit_agent_coding_tools::AdvisorBackend>,
    ) {
        self.advisor_backend = Some(backend);
    }

    /// Override the summarizer with an infallible implementation. Production
    /// compaction uses the fail-closed default; this adapter primarily keeps
    /// deterministic test/custom summarizers source-compatible.
    pub fn with_summarizer(mut self, summarizer: Arc<dyn crate::compactor::Summarizer>) -> Self {
        self.summarizer = Arc::new(crate::compactor::InfallibleAdapter::new(summarizer));
        self
    }

    /// Override the authoritative compaction summarizer with a fallible path.
    pub fn with_compaction_summarizer(
        mut self,
        summarizer: Arc<dyn crate::compactor::FallibleSummarizer>,
    ) -> Self {
        self.summarizer = summarizer;
        self
    }

    pub fn with_compaction_archive_sink(
        mut self,
        sink: Arc<dyn crate::compaction_archive::CompactionArchiveSink>,
    ) -> Self {
        self.compaction_archive_sink = Some(sink);
        self
    }

    pub fn set_compaction_archive_sink(
        &mut self,
        sink: Arc<dyn crate::compaction_archive::CompactionArchiveSink>,
    ) {
        self.compaction_archive_sink = Some(sink);
    }

    pub fn set_compaction_decision_provider(
        &mut self,
        provider: Arc<dyn crate::compaction_archive::CompactionDecisionProvider>,
    ) {
        self.compaction_decision_provider = Some(provider);
    }

    /// FM-178: live session compaction lineage (ported codex `RolloutLineage`).
    pub fn compaction_lineage(&self) -> &crate::compaction_archive::CompactionRolloutLineage {
        &self.compaction_lineage
    }

    /// ENG-32: restore a previously-persisted compaction lineage into a
    /// freshly constructed session. A host that checkpoints
    /// `compaction_lineage()` (it derives `Serialize`/`Deserialize`) calls
    /// this before resuming a turn so `materialize_compaction_lineage`
    /// continues to reconstruct full visible history across a process
    /// restart, not just within one process lifetime. Only meaningful before
    /// any turn has run on this instance; calling it later replaces whatever
    /// lineage this instance had already accumulated, which is never what a
    /// resuming host wants mid-session.
    pub fn set_compaction_lineage(
        &mut self,
        lineage: crate::compaction_archive::CompactionRolloutLineage,
    ) {
        self.compaction_lineage = lineage;
    }

    /// FM-178: reconstruct the visible history this session has compacted
    /// away, independently of the currently compacted context: all of it while it is small, then
    /// the newest passes (`LINEAGE_TEXT_BYTES`). Older text is in the session's compaction
    /// archives and stored lineage rows.
    pub fn materialize_compaction_lineage(
        &self,
    ) -> Vec<rightkit_agent_engine_protocol::TranscriptMessage> {
        self.compaction_lineage.materialize()
    }

    /// Wire a post-compaction memory-block provider. When set, every
    /// authoritative compaction invokes the provider fresh (no caching) and
    /// injects the returned block immediately after the post-compaction
    /// continuation marker, replacing any prior sentinel-scoped block for
    /// this session. The bin wires its `session_memory_block` builder here
    /// so live compaction re-injects the same durable-memory view that
    /// turn-0 already established.
    pub fn set_memory_block_provider(
        &mut self,
        provider: Arc<dyn crate::compactor::MemoryBlockProvider>,
    ) {
        self.memory_block_provider = Some(provider);
    }

    /// Attach an operator-question callback used by the `ask_user` tool.
    pub fn set_questioner(
        &mut self,
        questioner: Arc<dyn rightkit_agent_coding_tools::UserQuestioner>,
    ) {
        self.questioner = Some(questioner);
    }

    /// Attach the existing authenticated Membrane adapter used by run_program.
    #[cfg(feature = "host")]
    pub fn set_context_tool_dispatcher(
        &mut self,
        dispatcher: Arc<dyn rightkit_agent_coding_tools::code_mode::ContextToolDispatcher>,
    ) {
        self.context_tool_dispatcher = Some(dispatcher);
    }

    /// The attached question broker, giving up as soon as the turn is stopped.
    pub(in crate::engine) fn stoppable_questioner(
        &self,
    ) -> Option<Arc<dyn rightkit_agent_coding_tools::UserQuestioner>> {
        let inner = self.questioner.clone()?;
        Some(Arc::new(StoppableQuestioner {
            inner,
            interrupt: self.interrupt_rx.clone(),
        }))
    }

    /// The attached plan broker, giving up as soon as the turn is stopped.
    pub(in crate::engine) fn stoppable_plan_exit(
        &self,
    ) -> Option<Arc<dyn rightkit_agent_coding_tools::PlanExit>> {
        let inner = self.plan_exit.clone()?;
        Some(Arc::new(StoppablePlanExit {
            inner,
            interrupt: self.interrupt_rx.clone(),
        }))
    }

    /// Attach a plan-exit callback used by the `exit_plan_mode` tool.
    pub fn set_plan_exit(&mut self, plan_exit: Arc<dyn rightkit_agent_coding_tools::PlanExit>) {
        self.plan_exit = Some(plan_exit);
    }

    /// Attach a live message dispatcher used by the `send_message` tool.
    pub fn set_message_dispatcher(
        &mut self,
        dispatcher: Arc<dyn rightkit_agent_coding_tools::MessageDispatcher>,
    ) {
        self.message_dispatcher = Some(dispatcher);
    }

    /// Attach a live team directory used by team tools.
    pub fn set_team_directory(
        &mut self,
        directory: Arc<dyn rightkit_agent_coding_tools::TeamDirectory>,
    ) {
        self.team_directory = Some(directory);
    }

    /// Attach an MCP manager used by the dynamic MCP tools.
    pub fn set_mcp(&mut self, mcp: Arc<rightkit_mcp::agent_mcp::McpManager>) {
        self.mcp = Some(mcp);
    }

    pub fn set_interrupt_receiver(&mut self, rx: tokio::sync::watch::Receiver<bool>) {
        self.interrupt_rx = Some(rx);
        // Keep one session-lifetime watcher in addition to per-call watchers.
        // A completed call drops its cancel sender; this watcher ensures a
        // later turn interrupt still reaches shells started by that turn.
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        drop(cancel_tx);
        self.propagate_cancel_to_background_shells(
            crate::engine::tool_dispatch::SESSION_INTERRUPT_WATCHER_ID,
            cancel_rx,
        );
    }

    /// Attach a live permission-mode channel; the current value is adopted at the
    /// start of each turn.
    pub fn set_permission_mode_receiver(
        &mut self,
        rx: tokio::sync::watch::Receiver<PermissionMode>,
    ) {
        self.permission_mode_rx = Some(rx);
    }

    /// Attach the live active-model compaction-capability channel.
    pub fn set_compaction_policy_receiver(
        &mut self,
        rx: tokio::sync::watch::Receiver<crate::compaction_policy::CompactionModelPolicy>,
    ) {
        self.compaction_policy_rx = Some(rx);
        self.refresh_compaction_policy();
    }

    /// Refresh the permission mode from the live channel, if one is attached.
    pub(super) fn refresh_permission_mode(&mut self) {
        if let Some(rx) = &self.permission_mode_rx {
            self.permission_mode = *rx.borrow();
        }
    }

    pub(super) fn refresh_compaction_policy(&mut self) {
        if let Some(rx) = &mut self.compaction_policy_rx {
            self.compaction_policy = rx.borrow_and_update().clone();
            self.usage
                .set_window(self.compaction_policy.context_window_tokens.unwrap_or(0));
            self.summarizer
                .set_max_output_tokens(self.compaction_policy.summary_max_output_tokens);
        }
    }

    /// Refresh host-owned policy inputs before retry-wake eligibility is
    /// evaluated. This is also used by the host while a session is idle.
    pub fn refresh_compaction_revision_inputs(&mut self) {
        self.refresh_permission_mode();
        self.refresh_compaction_policy();
        if let Some(capacity) = self.compaction_policy.context_window_tokens {
            self.observe_host_revision("capacity", Some(&capacity.to_string()));
        } else {
            self.observe_host_revision("capacity", None);
        }
        if let Some(reserve) = self.compaction_policy.reserve_tokens {
            self.observe_host_revision("reserve", Some(&reserve.to_string()));
        } else {
            self.observe_host_revision("reserve", None);
        }
        let authorization_policy = if self.abac_pdp.is_some() {
            None
        } else {
            let rules = match &self.permission_rules {
                Some(rules) => rules
                    .lock()
                    .ok()
                    .map(|rules| canonical_rule_revision(&rules)),
                None => Some(canonical_json(serde_json::json!(["rules-v1", "none"]))),
            };
            rules.map(|rules| {
                canonical_json(serde_json::json!([
                    "compaction-authorization-v1",
                    format!("{:?}", self.permission_mode),
                    format!("{:?}", self.workspace_trust),
                    rules,
                ]))
            })
        };
        self.observe_host_revision("policy", authorization_policy.as_deref());
    }

    pub fn set_approval_store(
        &mut self,
        store: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>,
    ) {
        self.pending_approvals = store;
    }

    pub fn set_approval_context_store(
        &mut self,
        store: Arc<Mutex<HashMap<String, rightkit_agent_engine_protocol::PendingApprovalContext>>>,
    ) {
        self.pending_approval_contexts = store;
    }

    /// Attach an external credential-request registry, mirroring
    /// `set_approval_store` (ENG-94): the daemon/FFI layer constructs and
    /// retains its own `Arc<Mutex<PendingCredentialRequests>>` and passes it
    /// in here so it can list/resolve requests from outside the engine using
    /// the same shared handle the engine inserts into mid-turn.
    pub fn set_credential_request_store(
        &mut self,
        store: Arc<Mutex<crate::credential_request::PendingCredentialRequests>>,
    ) {
        self.pending_credential_requests = store;
    }

    /// Non-consuming snapshot of every credential request currently awaiting
    /// an operator response for this session. Safe to call repeatedly and
    /// concurrently with a resolve: listing never removes or invalidates a
    /// pending entry (see `PendingCredentialRequests::pending`). Carries only
    /// the credential's identity/reason — never a secret value, since none is
    /// ever stored in the registry.
    pub fn list_pending_credential_requests(
        &self,
    ) -> Vec<crate::credential_request::CredentialRequest> {
        self.pending_credential_requests.lock().unwrap().pending()
    }

    /// Resolve one pending credential request by `tool_call_id`, delivering
    /// `resume` to the paused tool call awaiting it. Returns `true` if a
    /// pending request was found and resolved; single-use, mirroring
    /// approval resolution — a second call for the same id (e.g. a duplicate
    /// UI submission) finds nothing left to resolve and returns `false`
    /// rather than redelivering or replaying a credential.
    ///
    /// The secret carried inside `CredentialResume::Supplied` travels only
    /// through this oneshot channel to the paused tool call; this accessor
    /// does not log it, place it in the transcript, or otherwise persist it.
    pub fn resolve_credential_request(
        &mut self,
        tool_call_id: &str,
        resume: crate::credential_request::CredentialResume,
    ) -> bool {
        self.pending_credential_requests
            .lock()
            .unwrap()
            .take_and_resolve(tool_call_id, resume)
    }

    pub fn set_cancel_token_store(
        &mut self,
        store: Arc<Mutex<HashMap<String, tokio::sync::watch::Sender<bool>>>>,
    ) {
        self.cancel_tokens = store;
    }

    /// Attach a steering channel. Wire strings are parsed into typed
    /// interjection directives at the loop boundary; callers that predate the
    /// typed contract remain source-compatible.
    pub fn set_steer_receiver(&mut self, rx: tokio::sync::mpsc::Receiver<String>) {
        self.steer_rx = Some(rx);
    }

    /// `text` as a steering-channel message that the loop reads as guidance, even when it
    /// looks like a control command (`/stop`, `/reprompt ..`, a JSON directive).
    pub fn steer_message(text: &str) -> String {
        if InterjectionDirective::parse(text.to_string())
            == InterjectionDirective::Steer(text.to_string())
        {
            text.to_string()
        } else {
            serde_json::json!({ "kind": "steer", "text": text }).to_string()
        }
    }

    /// Close the steering channel and return, in order, the text no turn delivered.
    /// The host must stop its own senders in the same critical section.
    pub fn close_steer_channel(&mut self) -> Vec<String> {
        let Some(mut rx) = self.steer_rx.take() else {
            return Vec::new();
        };
        rx.close();
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|raw| match InterjectionDirective::parse(raw) {
                InterjectionDirective::Steer(text) | InterjectionDirective::Reprompt(text) => {
                    Some(text)
                }
                InterjectionDirective::Cancel { .. } => None,
            })
            .collect()
    }

    /// Attach asynchronous host-state observations. They are drained only at
    /// the next provider-turn boundary, before live steering is consumed.
    pub fn set_provider_boundary_receiver(
        &mut self,
        rx: crate::provider_turn_boundary::ProviderBoundaryReceiver,
    ) {
        self.provider_boundary_rx = Some(rx);
    }

    /// Notified when a tool catalog or MCP manager is published to this engine;
    /// wait on it between turns and then call `promote_provider_tools_at_idle`.
    pub fn provider_tools_published(&self) -> Option<std::sync::Arc<tokio::sync::Notify>> {
        self.provider_boundary_rx
            .as_ref()
            .map(crate::provider_turn_boundary::ProviderBoundaryReceiver::tools_published)
    }

    /// Call between turns: adopt a published tool catalog or MCP manager now,
    /// so the manager it replaces and its MCP leases are dropped at once.
    /// Text host state still waits for the next provider boundary. Returns
    /// whether anything was adopted.
    pub fn promote_provider_tools_at_idle(&mut self) -> bool {
        let Some(rx) = &mut self.provider_boundary_rx else {
            return false;
        };
        let promotion = self.provider_boundary_projection.promote_tools_at_idle(rx);
        let adopted = promotion.mcp.is_some() || promotion.tools.is_some();
        if let Some((manager, tools)) = promotion.mcp {
            self.mcp = Some(manager);
            self.llm.replace_tool_registry(tools.clone());
            self.tools = tools;
        }
        if let Some(tools) = promotion.tools {
            self.llm.replace_tool_registry(tools.clone());
            self.tools = tools;
        }
        adopted
    }

    /// Attach a sub-agent spawner.
    /// Attach a lifecycle hook bus. The engine will publish UserPromptSubmit and
    /// Pre/PostToolUse events for subscribers.
    pub fn set_hook_bus(&mut self, bus: rightkit_hooks::agent_hooks::HookBus) {
        self.hook_bus = Some(bus);
    }

    /// The output allowance the user configured (`model.max-tokens`; 0 is unset). Each request
    /// asks for it, and a reply cut off at it is asked again for more.
    pub fn set_configured_output_cap(&mut self, max_tokens: u32) {
        self.configured_output_cap = (max_tokens > 0).then_some(max_tokens);
    }

    /// Attach an optional per-tool guardian LLM reviewer (FEATURE-MATRIX
    /// §#87). Unset by default — leaving this uncalled keeps the guardian
    /// path a total no-op. See `guardian.rs` for the trait contract.
    pub fn set_guardian_reviewer(&mut self, guardian: Arc<dyn GuardianReviewer>) {
        self.guardian = Some(guardian);
    }

    pub(super) fn publish_hook(&self, event: rightkit_hooks::agent_hooks::HookEvent) {
        if let Some(bus) = &self.hook_bus {
            bus.publish(event);
        }
    }

    /// Mark this engine as a sub-agent so its completion gate runs
    /// `SubagentStop` hooks instead of `Stop`.
    pub fn set_subagent_role(&mut self, role: impl Into<String>) {
        self.subagent_role = Some(role.into());
    }

    /// Feed hook-provided `additionalContext` back to the model as a system
    /// note (same channel as the skill hints).
    pub(super) fn push_hook_context(&mut self, source: &str, context: &str) {
        let context = context.trim();
        if context.is_empty() {
            return;
        }
        // Bounded like Stop-gate text: a hook's stdout may be 256 KiB and this
        // runs once per tool call, so large context spills to the result store.
        let context = crate::tool_result_store::bound_gate_text(&mut self.tool_results, context);
        self.transcript
            .push_system(format!("[Hook context: {source}] {context}"));
    }

    /// Run the `<PREFIX>_HOOKS_JSON` chain for a lifecycle event, forward any
    /// `additionalContext` to the model, and log non-blocking errors. Returns
    /// the aggregated report so callers can honor a deny.
    pub(super) async fn run_lifecycle_hooks(
        &mut self,
        event: &str,
        extra_envs: &[(&'static str, String)],
    ) -> rightkit_hooks::agent_hooks::ChainReport {
        let Some(bus) = self.hook_bus.clone() else {
            return rightkit_hooks::agent_hooks::ChainReport::default();
        };
        let session_id = self.session_id.clone();
        let report = bus
            .run_event_hooks(event, &session_id, None, None, extra_envs)
            .await;
        for context in &report.additional_context {
            if event == "SessionStart" && crate::harness_options::stable_prefix() {
                // Taken at the first provider boundary, after the user's message, so what a hook
                // says about this session is not part of the system block.
                self.pending_hook_notes
                    .push((event.to_string(), context.clone()));
            } else {
                self.push_hook_context(event, context);
            }
        }
        for error in &report.errors {
            // A host that sets `hook_errors_as_tracing` gets a `tracing` event on the
            // `rightkit_hook` target (filterable with `RUST_LOG`); otherwise stderr.
            if crate::host_options::hook_errors_as_tracing() {
                tracing::warn!(target: "rightkit_hook", %event, %error, "hook error (non-blocking)");
            } else {
                eprintln!("[hook] {event} error (non-blocking): {error}");
            }
            self.emit_hook_error(&session_id, event, None, error);
        }
        report
    }

    /// Tell `FileChanged` hooks about each file this reply's own tool calls changed. Edits made
    /// outside the agent's tools are not seen: the engine runs no file watcher. A stop is checked before
    /// each file's hooks start; those already running are left to end.
    pub(super) async fn run_file_changed_hooks(
        &mut self,
        turn_results: &std::collections::HashMap<String, rightkit_agent_coding_tools::ToolResult>,
    ) {
        if self.hook_bus.is_none() {
            return;
        }
        let paths: std::collections::BTreeSet<String> = turn_results
            .values()
            .flat_map(|result| result.mutations.iter())
            .map(|mutation| mutation.path.display().to_string())
            .collect();
        for path in paths {
            if self.interrupt_is_pending() {
                self.note_skipped_hook("FileChanged", None);
                break;
            }
            self.run_lifecycle_hooks("FileChanged", &[("RIGHTKIT_HOOK_FILE", path)])
                .await;
        }
    }

    pub fn set_spawner(&mut self, spawner: Arc<dyn SubagentSpawner>) {
        self.spawner = Some(spawner);
    }

    /// Attach host-owned wait/interrupt control for spawned child identities.
    pub fn set_subagent_supervisor(
        &mut self,
        supervisor: Arc<dyn rightkit_agent_coding_tools::SubagentSupervisor>,
    ) {
        self.subagent_supervisor = Some(supervisor);
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn usage(&self) -> &UsageAccount {
        &self.usage
    }

    /// Set the per-1k-token prices used to compute this session's cost. Call at
    /// setup, before any usage has accrued. Assumes the caller resolved real
    /// pricing for the model; use [`Self::set_pricing_with_known`] when the
    /// model's pricing may be an unresolved fallback.
    pub fn set_pricing(&mut self, prompt_per_1k: f64, completion_per_1k: f64) {
        self.usage = UsageAccount::new(prompt_per_1k, completion_per_1k);
    }

    /// Same as `set_pricing`, but records whether the prices came from a
    /// curated table entry (`priced = true`) or a conservative fallback
    /// (`priced = false`). Downstream cost reporting (`UsageAccount::
    /// cost_usd_or_unknown`) uses this to report `null` instead of a guessed
    /// number for unpriced models.
    pub fn set_pricing_with_known(
        &mut self,
        prompt_per_1k: f64,
        completion_per_1k: f64,
        priced: bool,
    ) {
        self.usage = UsageAccount::with_known_pricing(prompt_per_1k, completion_per_1k, priced);
    }

    /// Price each request at the rates `resolver` returns for the model answering it, or at the
    /// session's own when it returns `None`.
    pub fn set_price_resolver(
        &mut self,
        resolver: std::sync::Arc<dyn Fn() -> Option<crate::usage::ModelPrices> + Send + Sync>,
    ) {
        self.price_resolver = Some(resolver);
    }

    /// Set the prompt-cache read and write prices (USD per 1k tokens) so cached turns are priced.
    /// Call after [`Self::set_pricing_with_known`], which resets the account.
    pub fn set_cache_prices_per_1k(&mut self, read: Option<f64>, creation: Option<f64>) {
        self.usage.set_cache_prices_per_1k(read, creation);
    }

    /// Set the long-prompt price tier; call after [`Self::set_pricing_with_known`], which resets the account.
    pub fn set_long_context_tier(&mut self, tier: Option<(u64, f64, f64)>) {
        self.usage.set_long_context_tier(tier);
    }

    /// Set the context window capacity (in tokens) for the active model so that
    /// `UsageUpdated.contextPercent` reports a meaningful fraction.
    pub fn set_window(&mut self, window_tokens: u64) {
        self.usage.set_window(window_tokens);
        self.compaction_policy = crate::compaction_policy::CompactionModelPolicy::known(
            "legacy-explicit-window",
            window_tokens,
            70,
            1,
            crate::compactor::MIN_SUMMARY_TOKENS,
        );
        self.summarizer
            .set_max_output_tokens(self.compaction_policy.summary_max_output_tokens);
    }

    pub fn set_compaction_policy(
        &mut self,
        policy: crate::compaction_policy::CompactionModelPolicy,
    ) {
        self.compaction_policy = policy;
        self.usage
            .set_window(self.compaction_policy.context_window_tokens.unwrap_or(0));
        self.summarizer
            .set_max_output_tokens(self.compaction_policy.summary_max_output_tokens);
    }

    pub fn compaction_policy(&self) -> &crate::compaction_policy::CompactionModelPolicy {
        &self.compaction_policy
    }

    /// CR-17: snapshot of THIS session's persistent breaker state, drawn
    /// from the same per-session coordinator `compact_context` uses. Exposed
    /// so operator surfaces (and tests) can observe consecutive-failure
    /// counts and trip state that now actually accumulate across turns.
    pub fn compaction_breaker_status(&self) -> crate::compactor::CompactorBreakerStatus {
        let provider = self.memory_block_provider.clone();
        crate::compaction_coordinator::coordinator_for(&self.session_id, || {
            let built = crate::compactor::Compactor::new(0, 8);
            if let Some(provider) = provider.clone() {
                built.with_memory_block_provider(provider)
            } else {
                built
            }
        })
        .breaker()
        .status()
    }

    /// CR-17: release this session's persistent compaction coordinator
    /// (prefire cache + breaker history). Call when a session is deleted or
    /// otherwise permanently retired so a long-running daemon does not
    /// accumulate one `Compactor` per session forever. Also drops this
    /// session's CR-18 envelope-meter and pending-retry state so a recycled
    /// session id starts from a clean meter.
    pub fn retire_compaction_coordinator(&self) {
        self.retire_runtime_collaboration();
    }

    /// CR-18 (3-1): difference the cumulative UsageAccount totals against
    /// the last step boundary; a nonzero delta is the just-completed call's
    /// logged envelope and becomes the session's pressure reading. When no
    /// new call completed since the last boundary the previous envelope is
    /// reused (pressure did not change); before the first completed call the
    /// zero envelope is returned.
    fn observe_post_call_envelope(&self) -> crate::compaction_policy::PostCallEnvelope {
        let mut guard = envelope_ledger()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.entry(self.session_id.clone()).or_default();
        // A fresh SessionEngine instance can reuse a session id (tests do);
        // totals that went backwards mean this ledger entry belongs to a dead
        // instance, so reset it rather than difference across instances.
        if self.usage.prompt_tokens < entry.seen_prompt
            || self.usage.completion_tokens < entry.seen_completion
            || self.usage.reasoning_tokens < entry.seen_reasoning
            || self.usage.cache_read_tokens < entry.seen_cache_read
            || self.usage.cache_creation_tokens < entry.seen_cache_creation
        {
            *entry = EnvelopeLedgerEntry::default();
        }
        let delta = crate::compaction_policy::PostCallEnvelope {
            prompt_tokens: self.usage.prompt_tokens - entry.seen_prompt,
            // Audit C8: reasoning tokens are billed as completion but never
            // resent, so they must not inflate context pressure.
            completion_tokens: (self.usage.completion_tokens - entry.seen_completion)
                .saturating_sub(self.usage.reasoning_tokens - entry.seen_reasoning),
            cache_read_tokens: self.usage.cache_read_tokens - entry.seen_cache_read,
            cache_creation_tokens: self.usage.cache_creation_tokens - entry.seen_cache_creation,
        };
        entry.seen_prompt = self.usage.prompt_tokens;
        entry.seen_completion = self.usage.completion_tokens;
        entry.seen_reasoning = self.usage.reasoning_tokens;
        entry.seen_cache_read = self.usage.cache_read_tokens;
        entry.seen_cache_creation = self.usage.cache_creation_tokens;
        if delta.context_tokens() > 0 {
            entry.last = delta;
        }
        entry.last
    }

    /// CR-18 invariant 3: ONE pressure meter for every compaction decision.
    /// Reads the last logged post-call envelope; falls back to the
    /// UsageAccount estimate only before the first completed call of the
    /// session.
    pub(super) fn pressure_meter_tokens(&self) -> u64 {
        let guard = envelope_ledger()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match guard.get(&self.session_id) {
            Some(entry) if entry.last.context_tokens() > 0 => entry.last.context_tokens(),
            _ => self.usage.context_tokens,
        }
    }

    fn exclude_summary_usage_from_pressure(&self) {
        let mut guard = envelope_ledger()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.entry(self.session_id.clone()).or_default();
        entry.seen_prompt = self.usage.prompt_tokens;
        entry.seen_completion = self.usage.completion_tokens;
        entry.seen_reasoning = self.usage.reasoning_tokens;
        entry.seen_cache_read = self.usage.cache_read_tokens;
        entry.seen_cache_creation = self.usage.cache_creation_tokens;
    }

    fn reset_pressure_from_rebuilt_context(&self, context_tokens: u64) {
        let mut guard = envelope_ledger()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.entry(self.session_id.clone()).or_default();
        entry.last = crate::compaction_policy::PostCallEnvelope {
            prompt_tokens: context_tokens,
            ..Default::default()
        };
        entry.seen_prompt = self.usage.prompt_tokens;
        entry.seen_completion = self.usage.completion_tokens;
        entry.seen_reasoning = self.usage.reasoning_tokens;
        entry.seen_cache_read = self.usage.cache_read_tokens;
        entry.seen_cache_creation = self.usage.cache_creation_tokens;
    }

    /// CR-18 (mechanism 3-3): the cheap-first escalation target, derived
    /// from the SAME logged-envelope meter that triggers compaction: how far
    /// the session sits past its automatic boundary. Pruning alone may finish
    /// the job only when the surviving fold-away set measures at or under
    /// this overage; anything larger still needs a real summary.
    fn escalation_trigger_tokens(&self) -> u32 {
        let boundary = self.compaction_policy.auto_trigger_tokens().unwrap_or(0);
        (self.pressure_meter_tokens().saturating_sub(boundary)).min(u32::MAX as u64) as u32
    }

    /// User-triggered compaction. This intentionally bypasses the automatic
    /// threshold while using the exact same authoritative engine operation.
    pub async fn compact_context_now(&mut self) -> Result<CompactionOutcome, EngineError> {
        self.refresh_compaction_policy();
        self.compact_context_with_kind(
            crate::compactor::CompactionCommandKindV1::Manual,
            crate::compactor::next_compaction_command_id().to_string(),
        )
        .await
    }

    pub async fn compact_context_automatic(&mut self) -> Result<CompactionOutcome, EngineError> {
        self.refresh_compaction_policy();
        self.compact_context().await
    }

    /// VG-002 tier 3: reactive compaction after the provider rejected the
    /// request for context size. Same authoritative operation as the automatic
    /// path, but reported under its own `overflow` tier/trigger.
    pub async fn compact_context_overflow(&mut self) -> Result<CompactionOutcome, EngineError> {
        self.refresh_compaction_policy();
        self.compact_context_with_kind(
            crate::compactor::CompactionCommandKindV1::Overflow,
            crate::compactor::next_compaction_command_id().to_string(),
        )
        .await
    }

    pub async fn compact_context_automatic_retry(
        &mut self,
    ) -> Result<CompactionOutcome, EngineError> {
        self.refresh_compaction_policy();
        self.compact_context_with_kind(
            crate::compactor::CompactionCommandKindV1::AutomaticRetry,
            crate::compactor::next_compaction_command_id().to_string(),
        )
        .await
    }

    /// Serialized command seam shared by API delivery and engine-internal
    /// automatic triggers. The caller owns FIFO admission; this method owns
    /// the typed command meaning while the engine's `&mut self` is held.
    pub async fn execute_compaction_command(
        &mut self,
        command: crate::compactor::CompactionCommandV1,
    ) -> Result<CompactionOutcome, EngineError> {
        tracing::debug!(
            session_id = %self.session_id,
            command_id = command.id,
            command_kind = ?command.kind,
            "execute serialized compaction command"
        );
        if matches!(
            command.kind,
            crate::compactor::CompactionCommandKindV1::AutomaticRetry
        ) && !crate::compactor::pending_retry_exists(&self.session_id)
        {
            return Err(EngineError::Compaction(
                "automatic compaction retry skipped: pending decision no longer exists".into(),
            ));
        }
        let trigger = match command.kind {
            crate::compactor::CompactionCommandKindV1::Manual => "manual",
            crate::compactor::CompactionCommandKindV1::Overflow => "overflow",
            _ => "automatic",
        };
        let sid = self.session_id.clone();
        let command_id = command.id.to_string();
        // PreCompact: publish for subscribers, then run configured hooks. Not
        // a gate: compaction protects the context window, so a hook cannot
        // veto it (additionalContext is still forwarded).
        self.publish_hook(rightkit_hooks::agent_hooks::HookEvent::PreCompact {
            session_id: sid.clone(),
        });
        self.run_lifecycle_hooks(
            "PreCompact",
            &[("RIGHTKIT_HOOK_TRIGGER", trigger.to_string())],
        )
        .await;
        self.emit(|seq| ProtocolEvent::SessionCompactionStarted {
            session_id: sid,
            seq,
            created_at: now_iso(),
            trigger: trigger.into(),
            command_id: command_id.clone(),
        });
        self.refresh_compaction_policy();
        // `/compact <instructions>`: the user's focus text steers this one
        // summarization only; it is cleared whether or not the run succeeds.
        self.summarizer
            .set_instructions(command.instructions.clone());
        // Dropping the future mid-compaction (an interrupt) clears it too, through the guard.
        let instructions_guard = ClearCompactionInstructions(self.summarizer.clone());
        let result = self
            .compact_context_with_kind(command.kind, command_id.clone())
            .await;
        drop(instructions_guard);
        match &result {
            Ok(outcome) if !outcome.compacted => self.emit_compaction_failed(
                command.kind,
                &command_id,
                "nothing eligible to compact",
            ),
            Err(error) => {
                self.emit_compaction_failed(command.kind, &command_id, &error.to_string())
            }
            // Tools rule 58 `PostCompact`: fires after a compaction that changed
            // the transcript. Like `PreCompact` it cannot veto anything.
            Ok(_) => {
                self.run_lifecycle_hooks(
                    "PostCompact",
                    &[("RIGHTKIT_HOOK_TRIGGER", trigger.to_string())],
                )
                .await;
            }
        }
        result
    }

    pub fn compaction_retry_wake_eligible(
        &self,
        snapshot: &crate::compactor::CompactionSnapshotV1,
    ) -> bool {
        crate::compactor::pending_retry_wake_eligible(&self.session_id, snapshot)
    }

    pub(super) fn auto_compaction_due(&mut self) -> bool {
        self.refresh_compaction_policy();
        // FM-065: the live, per-turn compaction checkpoint. Project the
        // image-payload cost into the context-fit decision via
        // `ensure_context_fits` so an image-heavy session trips
        // `AutoCompact`/`CriticalSync` on projected cost, not just the
        // text-only envelope count. This is the single production dispatch
        // point for the retained four-tier policy (was test-only before).
        let envelope = self.observe_post_call_envelope();
        let inline_images = self.transcript.inline_images();
        // `pressure` is the figure the tier is decided on; `projected_images` is the image count
        // `ensure_context_fits` still adds on top of it; `prefire_pressure` and `prefire_images`
        // are the same two figures for the prefire gate.
        let (pressure, projected_images, prefire_pressure, prefire_images) =
            if crate::host_options::compaction_flat_image_tokens() {
                // Audit C8: count each image exactly once. The provider envelope already includes
                // the images it saw; the local estimate tokenizes text with base64 payloads
                // blanked and adds IMAGE_TOKEN_COST per image.
                let text_estimate = u64::from(self.transcript.estimated_tokens_without_images());
                let image_estimate =
                    inline_images.saturating_mul(crate::compaction_policy::IMAGE_TOKEN_COST);
                let pressure = std::cmp::max(
                    envelope.context_tokens(),
                    text_estimate.saturating_add(image_estimate),
                );
                (pressure, 0, pressure, 0)
            } else {
                let estimate = u64::from(self.transcript.estimated_tokens());
                let context_tokens = envelope.context_tokens().max(estimate);
                // Audit C8: the provider-reported envelope already counts the images it saw, and
                // the transcript estimate is text-only. Project image cost only on top of the
                // estimate, never on top of a measured envelope.
                let measured_includes_images = envelope.context_tokens() >= estimate;
                let projected_images = if measured_includes_images {
                    0
                } else {
                    inline_images
                };
                (
                    context_tokens,
                    projected_images,
                    self.pressure_meter_tokens(),
                    inline_images,
                )
            };
        // Usage-reported window exhaustion: the last call's input plus output
        // already filled the known window, so compact before the next request
        // whatever tier the pressure meter alone would pick.
        if crate::compaction_policy::is_silent_usage_overflow(&self.compaction_policy, &envelope) {
            self.flag_silent_usage_overflow(&envelope);
            return true;
        }
        let action = crate::compaction_policy::ensure_context_fits(
            &self.compaction_policy,
            pressure,
            projected_images,
            crate::compaction_policy::DEFAULT_PREFIRE_LEAD_PERCENT,
            crate::compaction_policy::DEFAULT_CRITICAL_LEAD_PERCENT,
        );
        if matches!(
            action,
            crate::compaction_policy::CompactionAction::None
                | crate::compaction_policy::CompactionAction::Prefire
        ) && crate::harness_options::priced_compact()
            && self.priced_compaction_due()
        {
            self.compacting_for_price = true;
            return true;
        }
        match action {
            // Below the prefire window: nothing to do.
            crate::compaction_policy::CompactionAction::None => false,
            // Inside the prefire window: start a background summary (well
            // before the real trigger) so a valid result is cached by the
            // time `compact_context` fires for real.
            crate::compaction_policy::CompactionAction::Prefire => {
                self.maybe_spawn_prefire(prefire_pressure, prefire_images);
                false
            }
            // At/over the automatic trigger: block the hot path and compact now.
            crate::compaction_policy::CompactionAction::AutoCompact => true,
            // At/over the critical boundary: the session is about to be
            // rejected by the provider. Surface the observation and compact
            // synchronously now (jcode `ensure_context_fits` hard-compacts at
            // its critical threshold; refusing here left the session to hit a
            // provider overflow instead). Manual `/compact` stays available
            // at every tier as the floor.
            crate::compaction_policy::CompactionAction::CriticalSync => {
                self.flag_critical_compaction_required(inline_images);
                true
            }
        }
    }

    /// The history as the next request sends it. With `late_clear`, no old tool output is cleared
    /// before the first compaction, unless the model's prices rise for a long prompt.
    pub(crate) fn wire_view(&self, canonical: &[TranscriptMessage]) -> Vec<TranscriptMessage> {
        if crate::harness_options::late_clear()
            && crate::harness_options::priced_compact()
            && (crate::harness_options::never_clear()
                || crate::priced_compaction::clearing_only_costs(&self.usage.current_prices()))
            && !canonical
                .iter()
                .any(|message| matches!(message, TranscriptMessage::Compact { .. }))
        {
            return canonical.to_vec();
        }
        self.wire_projection.project_measured(
            canonical,
            self.compaction_policy.context_window_tokens,
            self.transcript.json_array_len_of(canonical),
        )
    }

    /// `priced_compact`: whether compacting now is cheaper than carrying the history. An
    /// attempt that does not compact is not repeated until the history has grown by a quarter.
    fn priced_compaction_due(&mut self) -> bool {
        let policy =
            crate::priced_compaction::PricedPolicy::for_prices(&self.usage.current_prices());
        // What can be folded is at most the whole transcript, so a transcript under either limit
        // needs no measuring.
        let whole = u64::from(self.transcript.estimated_tokens());
        if whole < policy.min_evict.max(self.priced_retry_floor) {
            return false;
        }
        let canonical = self.transcript.messages();
        let wire = self.wire_view(canonical);
        let sizes = crate::priced_compaction::measure(
            canonical,
            &wire,
            self.compaction_policy.summary_max_output_tokens,
        );
        let verdict = crate::priced_compaction::evaluate(
            &policy,
            &sizes,
            self.usage.context_tokens,
            self.replies_seen,
        );
        if !verdict.pays || sizes.evictable < self.priced_retry_floor {
            return false;
        }
        self.priced_retry_floor = sizes.evictable.saturating_add(sizes.evictable / 4);
        let number = |name: &str, value: String| (name.to_string(), value);
        let fields = std::collections::HashMap::from([
            number("evictableTokens", sizes.evictable.to_string()),
            number("keptTokens", sizes.kept.to_string()),
            number("expectedSummaryTokens", sizes.summary.to_string()),
            number("summarizerInputTokens", sizes.summarizer_input.to_string()),
            number("remainingRequests", verdict.remaining_requests.to_string()),
            number("saving", format!("{:.0}", verdict.saving)),
            number("cost", format!("{:.0}", verdict.cost)),
        ]);
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: self.session_id.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("priced-compaction-{}", self.replies_seen),
                kind: "compaction_priced_trigger".to_string(),
                subject: self.session_id.to_string(),
                summary: "carrying the history costs more than compacting it; compacting before the next provider call".to_string(),
                fields,
                created_at: now_iso(),
            },
        });
        true
    }

    /// FM-065: emit an orchestration observation recording that the session
    /// has crossed the critical-sync boundary and is being compacted
    /// synchronously on the hot path.
    fn flag_critical_compaction_required(&self, inline_images: u64) {
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: self.session_id.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("critical-compaction-{}", self.session_id),
                kind: "compaction_critical_sync".to_string(),
                subject: self.session_id.to_string(),
                summary: "context exceeds critical-sync boundary; compacting synchronously before the next provider call".to_string(),
                fields: std::collections::HashMap::from([
                    ("sessionId".to_string(), self.session_id.to_string()),
                    ("inlineImages".to_string(), inline_images.to_string()),
                ]),
                created_at: now_iso(),
            },
        });
    }

    /// Record that the provider's reported usage filled the known window and the
    /// session is being compacted before the next provider call.
    fn flag_silent_usage_overflow(&self, envelope: &crate::compaction_policy::PostCallEnvelope) {
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: self.session_id.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("silent-overflow-{}", self.session_id),
                kind: "compaction_usage_window_exhausted".to_string(),
                subject: self.session_id.to_string(),
                summary: "usage-reported window exhaustion: the last call's input plus output reached the context window; compacting before the next provider call".to_string(),
                fields: std::collections::HashMap::from([
                    ("sessionId".to_string(), self.session_id.to_string()),
                    ("contextTokens".to_string(), envelope.context_tokens().to_string()),
                    ("completionTokens".to_string(), envelope.completion_tokens.to_string()),
                ]),
                created_at: now_iso(),
            },
        });
    }

    /// CR-17 (mechanism 2, background half, wired to the live path): if the
    /// session has crossed the prefire boundary but not yet the real
    /// compaction trigger, and no valid prefire is already cached for the
    /// CURRENT transcript prefix, spawn a background task that prepares one
    /// via `Compactor::prefire_prepare` and stores it on this session's
    /// persistent coordinator. The hot path (`compact_context`) then finds
    /// it via `prefire_still_valid` inside `prepare_authoritative` with zero
    /// additional model calls, PROVIDED the prefix has not mutated in the
    /// meantime (a rewind/edit invalidates it, exactly as designed).
    fn maybe_spawn_prefire(&mut self, pressure: u64, projected_images: u64) {
        // FM-065 and audit C8 (#380): gate on the same projected policy used by the trigger, on
        // the caller's own figures. With the host option `compaction_flat_image_tokens` the
        // pressure already holds each inline image once, so no image count is added here
        // (`projected_images` is 0); passing the meter reading plus the image count counted every
        // image twice.
        let action = crate::compaction_policy::ensure_context_fits(
            &self.compaction_policy,
            pressure,
            projected_images,
            crate::compaction_policy::DEFAULT_PREFIRE_LEAD_PERCENT,
            crate::compaction_policy::DEFAULT_CRITICAL_LEAD_PERCENT,
        );
        if !matches!(action, crate::compaction_policy::CompactionAction::Prefire) {
            return;
        }
        let provider = self.memory_block_provider.clone();
        let session_id = self.session_id.clone();
        let compactor = crate::compaction_coordinator::coordinator_for(&session_id, || {
            let built = crate::compactor::Compactor::new(0, 8);
            if let Some(provider) = provider.clone() {
                built.with_memory_block_provider(provider)
            } else {
                built
            }
        });
        if crate::harness_options::prefire_once() {
            self.spawn_early_summary(compactor);
            return;
        }
        let current_fingerprint =
            crate::compactor::prefire_fingerprint(&self.transcript, compactor.keep_recent);
        if compactor.prefired_fingerprint().as_deref() == Some(current_fingerprint.as_str()) {
            return;
        }
        {
            let mut tasks = prefire_tasks().lock().unwrap_or_else(|p| p.into_inner());
            if let Some((fingerprint, task)) = tasks.get(&session_id) {
                if fingerprint == &current_fingerprint && !task.is_finished() {
                    return;
                }
            }
            if let Some((_, old)) = tasks.remove(&session_id) {
                old.abort();
            }
        }
        let summarizer = self.summarizer.clone();
        let snapshot = self.transcript.messages().to_vec();
        let task_session = session_id.clone();
        let task_fingerprint = current_fingerprint.clone();
        let task = tokio::spawn(async move {
            let mut transcript = Transcript::new();
            transcript.replace(snapshot);
            if let Ok(Some(prefired)) = compactor.prefire_prepare(&transcript, summarizer).await {
                let current = prefire_tasks()
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&task_session)
                    .is_some_and(|(generation, _)| generation == &task_fingerprint);
                if current {
                    compactor.store_prefired(prefired);
                }
            }
        });
        prefire_tasks()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(session_id, (current_fingerprint, task));
    }

    /// `prefire_once`: start the one early summary of this compaction cycle, unless it is
    /// there, under way, or was tried and failed. Only a rewind behind it starts another.
    fn spawn_early_summary(&self, compactor: Arc<crate::compactor::Compactor>) {
        let kept = compactor.keeps_early();
        if compactor.has_early(&self.transcript) {
            return;
        }
        // One that was kept and no longer fits was made before a rewind.
        let rewound = kept;
        let mut tasks = prefire_tasks().lock().unwrap_or_else(|p| p.into_inner());
        let history = self.transcript.len();
        if let Some((started_at, _)) = tasks.get(&self.session_id) {
            // The entry goes when the compaction starts. A history shorter than the one it
            // was started for was rewound.
            if !rewound && started_at.parse::<usize>().is_ok_and(|len| history >= len) {
                return;
            }
        }
        let summarizer = self.summarizer.clone();
        let snapshot = self.transcript.messages().to_vec();
        let task = tokio::spawn(async move {
            let mut transcript = Transcript::new();
            transcript.replace(snapshot);
            if let Err(error) = compactor.prepare_early(&transcript, summarizer).await {
                tracing::debug!(%error, "the early compaction summary failed");
            }
        });
        if let Some((_, old)) = tasks.insert(self.session_id.clone(), (history.to_string(), task)) {
            old.abort();
        }
    }

    pub(super) async fn compact_context(&mut self) -> Result<CompactionOutcome, EngineError> {
        self.compact_context_with_kind(
            crate::compactor::CompactionCommandKindV1::Automatic,
            crate::compactor::next_compaction_command_id().to_string(),
        )
        .await
    }

    async fn compact_context_with_kind(
        &mut self,
        command_kind: crate::compactor::CompactionCommandKindV1,
        command_id: String,
    ) -> Result<CompactionOutcome, EngineError> {
        let pending_prefire = prefire_tasks()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.session_id);
        if let Some((_, mut task)) = pending_prefire {
            // An early summary under way is nearly all of the work this compaction needs.
            let ended = if crate::harness_options::prefire_once() {
                tokio::time::timeout(EARLY_SUMMARY_WAIT, &mut task)
                    .await
                    .ok()
            } else {
                None
            };
            let ended = match ended {
                Some(ended) => ended,
                None => {
                    task.abort();
                    task.await
                }
            };
            if let Err(error) = ended {
                if error.is_panic() {
                    tracing::error!(%error, "the compaction prefire task panicked");
                }
            }
        }
        if self.usage.exceeds_budget(self.budget_ceiling_usd) {
            let (used, ceiling) = (self.usage.cost_usd, self.budget_ceiling_usd);
            self.emit_budget_exceeded();
            return Err(EngineError::Compaction(format!(
                "budget ceiling reached before compaction (${:.4} / ${:.4})",
                used, ceiling
            )));
        }

        // ENG-104: stamp user pins onto the live transcript before the
        // compactor reads it, so `compactor_preservation` sees the `pinned`
        // bit it already honours. Both compaction entry points funnel through
        // here (`compact_context_now` delegates), so this is the one place a
        // pin can be applied without racing a concurrent compaction.
        crate::compaction_coordinator::apply_pinned_context_for(
            &self.session_id,
            &mut self.transcript,
        );
        let pinned_messages = self
            .transcript
            .messages()
            .iter()
            .filter(|message| crate::compactor::is_pinned(message))
            .cloned()
            .collect::<Vec<_>>();
        let pinned_digest = crate::compaction_archive::transcript_digest(&pinned_messages);
        self.observe_host_revision("pin", Some(&pinned_digest));
        if let Some(capacity) = self.compaction_policy.context_window_tokens {
            self.observe_host_revision("capacity", Some(&capacity.to_string()));
        } else {
            self.observe_host_revision("capacity", None);
        }
        if let Some(reserve) = self.compaction_policy.reserve_tokens {
            self.observe_host_revision("reserve", Some(&reserve.to_string()));
        } else {
            self.observe_host_revision("reserve", None);
        }
        self.observe_compaction_accounting();
        self.observe_host_revision(
            "promotion",
            Some(&self.provider_boundary_projection.generation().to_string()),
        );
        let authorization_policy = if self.abac_pdp.is_some() {
            None
        } else {
            let rules = match &self.permission_rules {
                Some(rules) => rules
                    .lock()
                    .ok()
                    .map(|rules| canonical_rule_revision(&rules)),
                None => Some(canonical_json(serde_json::json!(["rules-v1", "none"]))),
            };
            rules.map(|rules| {
                canonical_json(serde_json::json!([
                    "compaction-authorization-v1",
                    format!("{:?}", self.permission_mode),
                    format!("{:?}", self.workspace_trust),
                    rules,
                ]))
            })
        };
        self.observe_host_revision("policy", authorization_policy.as_deref());

        // CR-18: sourced from the same logged-envelope meter that decides
        // trigger and escalation, so a failed attempt restores the pressure
        // reading the decision was made against.
        let previous_context_tokens = self.pressure_meter_tokens();
        let compaction_snapshot = self.compaction_snapshot();
        if let Some(feed) = &self.compaction_snapshot_feed {
            if let Ok(mut current) = feed.write() {
                // Engine owns transcript accounting; host owns every external
                // authority revision. Preserve host fields across refresh.
                current.request_generation = compaction_snapshot.request_generation;
                current.transcript_high_water = compaction_snapshot.transcript_high_water;
                current.transcript_digest = compaction_snapshot.transcript_digest.clone();
                current.tool_catalog_revision = compaction_snapshot.tool_catalog_revision;
                current.decision_expires_at_unix_ms =
                    compaction_snapshot.decision_expires_at_unix_ms;
            }
        }
        // Preserve the authority state used to prepare this summary. Refreshing
        // it after the await would silently admit a result prepared under stale
        // host policy, binding, or retained-context authority.
        let compaction_snapshot = self
            .compaction_snapshot_feed
            .as_ref()
            .and_then(|feed| feed.read().ok().map(|snapshot| snapshot.clone()))
            .unwrap_or(compaction_snapshot);
        let summarizer = self.summarizer.clone();
        // CR-17: pull the ONE persistent coordinator for this live session
        // rather than constructing a fresh `Compactor` per attempt. A fresh
        // instance on every call meant `prefired` and `breaker` -- both
        // per-instance fields -- could never accumulate state across turns:
        // no background prefire result would ever be found valid, and no
        // sequence of real failures could ever trip the breaker. See
        // `compaction_coordinator` for the registry this draws from.
        let provider = self.memory_block_provider.clone();
        let compactor = crate::compaction_coordinator::coordinator_for(&self.session_id, || {
            let built = crate::compactor::Compactor::new(0, 8);
            if let Some(provider) = provider.clone() {
                built.with_memory_block_provider(provider)
            } else {
                built
            }
        });
        // A person asked for this one, maybe with instructions the early summary never saw.
        if matches!(
            command_kind,
            crate::compactor::CompactionCommandKindV1::Manual
        ) {
            compactor.forget_early();
        }
        // A tripped breaker halts automatic attempts; manual and overflow still run.
        if matches!(
            command_kind,
            crate::compactor::CompactionCommandKindV1::Automatic
        ) && compactor.breaker().is_open()
        {
            return Ok(CompactionOutcome {
                compacted: false,
                summary: String::new(),
                dropped_count: 0,
                archive: None,
            });
        }
        // P2-3 / CR-16: rolling observation decay is a READ-TIME projection
        // (`DecayingObservationProjection::project`) over canonical history, not
        // a live-transcript mutation. The `ObservationMasker::mask(&mut
        // Transcript)` call that lived here mutated `self.transcript` in place
        // before compaction -- a direct violation of the append-only canonical
        // invariant (AB / mechanism 10). The wire path in `engine.rs` now
        // serves decay via `WireProjection::project` at request time, leaving
        // `self.transcript` (and the SQLite event ledger it seeds) untouched.
        // No compaction code in this file mutates the live transcript.
        // r5.32: refuse unchanged failure-relevant state before work & consume
        // at most one automatic retry under the pending-decision ledger lock.
        let pending_retry = crate::compactor::admit_pending_retry(
            &self.session_id,
            &compaction_snapshot,
            command_kind,
        )
        .map_err(EngineError::Compaction)?;
        let prior_attempts = pending_retry.as_ref().map(|p| p.attempts).unwrap_or(0);
        let escalation_target = pending_retry
            .as_ref()
            .map(|p| p.escalation_trigger_tokens)
            .unwrap_or_else(|| {
                if matches!(
                    command_kind,
                    crate::compactor::CompactionCommandKindV1::Automatic
                        | crate::compactor::CompactionCommandKindV1::Overflow
                ) {
                    // Tiers 2 and 3 exist to write the structured
                    // session-state summary with the model. Cheap non-model
                    // relief is tier 1 (wire-side tool-output decay) and runs
                    // before pressure builds; once a pressure-driven
                    // compaction is dispatched, a deterministic count digest
                    // would silently replace the summary. Target 0 means
                    // pruning short-circuits only when it eliminates the
                    // entire fold-away set.
                    0
                } else {
                    self.escalation_trigger_tokens()
                }
            });
        // The composed snapshot check above is the live retry authority.
        // A binding/accounting/policy transition can authorize a retry with
        // unchanged transcript; the legacy transcript-only retry helper would
        // incorrectly refuse that already-admitted attempt.
        let for_price = std::mem::take(&mut self.compacting_for_price)
            && matches!(
                command_kind,
                crate::compactor::CompactionCommandKindV1::Automatic
            );
        let mut attempt = if for_price {
            compactor
                .prepare_authoritative_for_price(
                    &self.transcript,
                    summarizer.clone(),
                    &self.session_id,
                    &self.workspace_root,
                    escalation_target,
                )
                .await
        } else {
            compactor
                .prepare_authoritative_with_trigger(
                    &self.transcript,
                    summarizer.clone(),
                    &self.session_id,
                    &self.workspace_root,
                    escalation_target,
                )
                .await
        };
        // A short history dominated by large tool output sits inside the
        // recent-message guard, so nothing is foldable. When pressure demanded
        // the compaction (automatic trigger or provider overflow), retry
        // keeping only the structural anchors so the window can recover.
        if matches!(attempt, Ok(None))
            && matches!(
                command_kind,
                crate::compactor::CompactionCommandKindV1::Automatic
                    | crate::compactor::CompactionCommandKindV1::Overflow
                    | crate::compactor::CompactionCommandKindV1::Manual
            )
        {
            attempt = compactor
                .prepare_authoritative_under_pressure(
                    &self.transcript,
                    summarizer.clone(),
                    &self.session_id,
                    &self.workspace_root,
                    escalation_target,
                )
                .await;
        }
        let compaction_usage = match (compactor.take_early_usage(), summarizer.take_usage()) {
            (Some(early), Some(last)) => Some(crate::compactor::CompactionUsage {
                prompt_tokens: early.prompt_tokens.saturating_add(last.prompt_tokens),
                completion_tokens: early
                    .completion_tokens
                    .saturating_add(last.completion_tokens),
                cache_read_tokens: early
                    .cache_read_tokens
                    .saturating_add(last.cache_read_tokens),
                cache_creation_tokens: early
                    .cache_creation_tokens
                    .saturating_add(last.cache_creation_tokens),
            }),
            (early, last) => early.or(last),
        };
        let tokens_before = u64::from(self.transcript.estimated_tokens());
        if let Some(usage) = compaction_usage {
            self.usage.record(
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.cache_read_tokens,
                usage.cache_creation_tokens,
            );
            self.exclude_summary_usage_from_pressure();
        }
        let result = match attempt {
            Ok(result) => {
                // Mechanism 6 (breaker): a completed authoritative prepare is
                // a real success for the live session's breaker, whether or
                // not a compaction was actually due (`Ok(None)` still means
                // the summarizer path -- if it ran -- did not error).
                compactor.breaker().record_success();
                result
            }
            Err(error) => {
                // The failed summary request is still billable, but it did not
                // replace the full model-facing context.
                self.usage.context_tokens = previous_context_tokens;
                if compaction_usage.is_some() {
                    self.emit_compaction_usage();
                }
                // Mechanism 6 (breaker), CR-17: route the failure through the
                // SAME persistent breaker every attempt for this session
                // shares, so three REAL failures in a row actually trip it.
                // `record_outcome` excludes user-cancels from the count (see
                // `compactor_breaker.rs`) -- pass the real `CompactError`
                // through unwrapped so a `Cancelled` variant is honored
                // rather than counted as a failure.
                compactor.breaker().record_outcome(&error);
                // Mechanism 7: schedule a bounded monotonic retry with a
                // strictly smaller escalation target; after
                // `MAX_COMPACTION_RETRIES` scheduled retries the ledger gives
                // up until a fresh attempt runs.
                crate::compactor::note_attempt_failed(
                    &self.session_id,
                    crate::compactor::SurfaceGeneration::observe(&self.transcript),
                    escalation_target,
                    prior_attempts,
                    Some(compaction_snapshot.clone()),
                );
                return Err(EngineError::Compaction(error.to_string()));
            }
        };
        let Some(mut result) = result else {
            // Close the started/compacted pair: a started event with no
            // terminal event would leave observers waiting forever.
            return Ok(CompactionOutcome {
                compacted: false,
                summary: String::new(),
                dropped_count: 0,
                archive: None,
            });
        };

        if crate::host_options::compaction_pins_open_tasks() {
            result.pin_open_tasks(&self.session_owned_tasks());
        }

        // Typed no-gain stop: a replacement that does not shrink the context
        // is refused before any archive or mutation, and recorded with its own
        // failure class so it neither trips the breaker nor loops.
        {
            let tokens_after_estimate = u64::from(crate::compactor::estimate_transcript_tokens(
                result.replacement_messages(),
            ));
            if !compaction_reduces_tokens(tokens_before, tokens_after_estimate) {
                self.usage.context_tokens = previous_context_tokens;
                if compaction_usage.is_some() {
                    self.emit_compaction_usage();
                }
                crate::compactor::note_attempt_failed_with_class(
                    &self.session_id,
                    crate::compactor::SurfaceGeneration::observe(&self.transcript),
                    escalation_target,
                    prior_attempts,
                    Some(compaction_snapshot.clone()),
                    crate::compactor::CompactionFailureClassV1::NoGain,
                );
                return Err(EngineError::CompactionNoGain {
                    tokens_before,
                    tokens_after: tokens_after_estimate,
                });
            }
        }
        // CR-16: capture the exact pre-compaction surface being archived plus
        // the canonical boundary it corresponds to, and build the immutable
        // projection record inside the SAME fail-closed call that archives the
        // transcript, so a sink that supports persistence stores the projection
        // atomically with the archive it describes. `current_high_water` is the
        // last canonical seq allocated before compaction began, so the
        // summarized range is [0, high_water] and the SessionCompacted marker
        // this pass emits lands strictly above it. A concurrent publisher that
        // allocates a seq after this read is excluded from the recorded range,
        // which can only UNDER-cover (a range verified against fewer rows than
        // exist) -- never over-delete.
        let pre_compaction_messages = self.transcript.messages().to_vec();
        let mut snapshot = compaction_snapshot;
        let summarized_through_seq =
            u32::try_from(self.conduit.current_high_water()).unwrap_or(u32::MAX);
        let projection = crate::compaction_archive::CompactionProjectionRecord::build(
            self.session_id.clone(),
            0,
            summarized_through_seq,
            &pre_compaction_messages,
            result.summary.clone(),
        );
        // FM-178 / CRA-11 (Z24 residual fix): build the lineage segment this
        // pass will record BEFORE calling the sink, using `result.dropped_count`
        // (the exact count of messages this compaction summarizes away) rather
        // than diffing transcript lengths after `commit_authoritative` -- so the
        // segment is ready to ride inside the SAME fail-closed `archive()` call
        // as the transcript and projection, instead of a second best-effort
        // call after the fact. That second call (`persist_lineage`, discarding
        // its own errors) was the hidden-partial-commit defect: a crash between
        // the two independent commits could leave a durable archive with no
        // lineage. One call, one transaction, all-or-nothing.
        let removed_prefix = result.removed_messages.clone();
        let start_ordinal = self.compaction_lineage.next_ordinal();
        let byte_length = serde_json::to_vec(&removed_prefix)
            .map(|encoded| encoded.len() as u64)
            .unwrap_or(0);
        let lineage_of_this_pass = crate::compaction_archive::CompactionRolloutLineage {
            segments: vec![crate::compaction_archive::CompactionLineageSegment {
                session_id: self.session_id.clone(),
                canonical_range: removed_prefix,
                start_ordinal,
                end: None,
                byte_length,
            }],
        };

        let failure_session = self.session_id.clone();
        let failure_generation = crate::compactor::SurfaceGeneration::observe(&self.transcript);
        let record_external_failure = |class, snapshot: &crate::compactor::CompactionSnapshotV1| {
            crate::compactor::note_attempt_failed_with_class(
                &failure_session,
                failure_generation,
                escalation_target,
                prior_attempts,
                Some(snapshot.clone()),
                class,
            );
        };
        let (federation_decision, federation_request_started_at) =
            if let Some(provider) = self.compaction_decision_provider.clone() {
                let (decision, started) = provider
                    .issue(&self.session_id, &snapshot)
                    .await
                    .map_err(|error| {
                        record_external_failure(
                            crate::compactor::CompactionFailureClassV1::FederationUnavailable,
                            &snapshot,
                        );
                        EngineError::Compaction(format!(
                            "federation admission unavailable: {error}"
                        ))
                    })?;
                snapshot = self
                    .bind_compaction_federation_revision(&snapshot, &decision)
                    .map_err(|error| {
                        record_external_failure(
                            crate::compactor::CompactionFailureClassV1::StaleSnapshot,
                            &snapshot,
                        );
                        EngineError::Compaction(error)
                    })?;
                (Some(decision), Some(started))
            } else {
                (None, None)
            };
        let archive = if let Some(sink) = self.compaction_archive_sink.clone() {
            match sink
                .archive(crate::compaction_archive::CompactionArchiveInput {
                    session_id: self.session_id.clone(),
                    created_at: now_iso(),
                    messages: pre_compaction_messages,
                    projection: Some(projection),
                    lineage: Some(lineage_of_this_pass.clone()),
                    snapshot: Some(snapshot.clone()),
                    federation_decision,
                    federation_request_started_at,
                })
                .await
            {
                Ok(receipt) => Some(receipt),
                Err(error) => {
                    record_external_failure(error.class, &snapshot);
                    self.usage.context_tokens = previous_context_tokens;
                    if compaction_usage.is_some() {
                        self.emit_compaction_usage();
                    }
                    return Err(EngineError::Compaction(format!(
                        "pre-compaction transcript archive failed; context retained: {error}"
                    )));
                }
            }
        } else {
            record_external_failure(
                crate::compactor::CompactionFailureClassV1::StorageUnavailable,
                &snapshot,
            );
            self.usage.context_tokens = previous_context_tokens;
            if compaction_usage.is_some() {
                self.emit_compaction_usage();
            }
            return Err(EngineError::Compaction(
                "pre-compaction transcript archive unavailable; context retained".into(),
            ));
        };
        // The sink committed the archive, projection, and lineage atomically;
        // only now does the in-memory lineage advance to match what is durable.
        if let Some(receipt) = archive.as_ref() {
            self.conduit
                .advance_committed_high_water(receipt.durable_high_water);
        }
        self.compaction_lineage
            .segments
            .extend(lineage_of_this_pass.segments);
        self.compaction_lineage
            .shed_text(crate::compaction_archive::LINEAGE_TEXT_BYTES);
        let summary = result.summary.clone();
        let dropped_count = result.dropped_count;
        let retained_turns = u32::try_from(result.retained_turns).unwrap_or(u32::MAX);
        compactor.commit_authoritative(&mut self.transcript, result);
        // Compaction rewrote model-visible context: earlier "already sent"
        // file reads are gone from it, so the next read must resend contents.
        self.read_cache.clear();
        // Pending eligibility clears only after the archive sink succeeded and
        // the in-memory transcript crosses the durable commit boundary.
        crate::compactor::note_attempt_succeeded(&self.session_id);

        // HCTX-004: a committed compaction is an expected prompt-cache break
        // and the point at which host-loaded context identities from earlier
        // epochs stop being trustworthy. Advance the epoch exactly once per
        // successful compaction and report it with the event.
        let epoch = archive
            .as_ref()
            .map(|receipt| receipt.compaction_epoch)
            .filter(|epoch| *epoch > 0)
            .unwrap_or_else(|| self.compaction_epoch.saturating_add(1));
        let predecessor_epoch = self.compaction_epoch;
        self.compaction_epoch = epoch;
        self.priced_retry_floor = 0;
        self.file_service
            .keep_shown_lines(self.transcript.messages().iter().filter_map(
                |message| match message {
                    TranscriptMessage::Tool { summary, .. } => Some(summary.as_str()),
                    _ => None,
                },
            ));
        let tokens_after = u64::from(self.transcript.estimated_tokens());
        let tier = compaction_tier_label(command_kind);
        tracing::info!(
            session_id = %self.session_id,
            tier,
            tokens_before,
            tokens_after,
            epoch,
            dropped_count,
            "context compacted; expected prompt-cache break"
        );
        let sid = self.session_id.clone();
        self.emit(|seq| ProtocolEvent::SessionCompacted {
            session_id: sid,
            seq,
            created_at: now_iso(),
            summary: summary.clone(),
            dropped_count: dropped_count as i32,
            tier: tier.into(),
            tokens_before,
            tokens_after,
            epoch,
            command_id: command_id.clone(),
            retained_turns,
        });
        self.emit_compaction_lineage(
            command_kind,
            &command_id,
            epoch,
            predecessor_epoch,
            archive.as_ref().map(|receipt| receipt.archive_id.as_str()),
        );
        // The next provider response will replace this estimate with measured
        // usage. Until then, avoid immediately retriggering the same summary.
        self.usage.context_tokens = tokens_after;
        self.reset_pressure_from_rebuilt_context(tokens_after);
        if compaction_usage.is_some() {
            self.emit_compaction_usage();
        }
        Ok(CompactionOutcome {
            compacted: true,
            summary,
            dropped_count,
            archive,
        })
    }

    /// The operator approved a plan with "approve and clear context": the engine context before the
    /// planning turn is replaced by one message holding the plan, so the work starts from the plan
    /// alone (A209-2). Model-free: the same authoritative boundary a replay applies, recorded as a
    /// `SessionCompacted` event (tier `plan`, `PLAN_CLEAR_RETAINED_TURNS`) so a restart rebuilds the
    /// same context. The human-facing transcript stays complete.
    pub(super) fn apply_plan_context_reset(&mut self, plan: &str) {
        // Read before the earlier messages (and the summaries naming owned tasks) are dropped.
        let owned_tasks = self.session_owned_tasks();
        let tokens_before = u64::from(self.transcript.estimated_tokens());
        let before_len = self.transcript.messages().len();
        let summary = format!(
            "The operator approved the plan below and cleared the earlier conversation. \
             Continue from this plan only.\n\n{plan}"
        );
        let summary = if crate::host_options::compaction_pins_open_tasks() {
            crate::compactor::with_open_tasks(&summary, &owned_tasks)
        } else {
            summary
        };
        let epoch = self.compaction_epoch.saturating_add(1);
        let compactor = {
            let built = crate::compactor::Compactor::new(
                0,
                crate::compactor::PLAN_CLEAR_RETAINED_TURNS as usize,
            );
            match self.memory_block_provider.clone() {
                Some(provider) => built.with_memory_block_provider(provider),
                None => built,
            }
        };
        let workspace_root = self.workspace_root.clone();
        compactor.replay_authoritative_boundary(
            &mut self.transcript,
            format!("compact-plan-{epoch}"),
            now_iso(),
            summary.clone(),
            0,
            &self.session_id,
            &workspace_root,
        );
        let after_len = self.transcript.messages().len();
        let dropped = before_len.saturating_sub(after_len);
        self.read_cache.clear();
        self.compaction_epoch = epoch;
        let tokens_after = u64::from(self.transcript.estimated_tokens());
        let sid = self.session_id.clone();
        self.emit(|seq| ProtocolEvent::SessionCompacted {
            session_id: sid,
            seq,
            created_at: now_iso(),
            summary,
            dropped_count: dropped as i32,
            tier: "plan".into(),
            tokens_before,
            tokens_after,
            epoch,
            command_id: String::new(),
            retained_turns: crate::compactor::PLAN_CLEAR_RETAINED_TURNS,
        });
        self.usage.context_tokens = tokens_after;
        self.reset_pressure_from_rebuilt_context(tokens_after);
    }

    /// Current compaction epoch (HCTX-004). Zero until the first successful
    /// compaction; strictly increases by one per compaction.
    pub fn compaction_epoch(&self) -> u64 {
        self.compaction_epoch
    }

    /// Restore the epoch when a session is resumed from durable storage so the
    /// counter never moves backwards across restarts.
    pub fn restore_compaction_epoch(&mut self, epoch: u64) {
        self.compaction_epoch = self.compaction_epoch.max(epoch);
    }

    /// Typed failure signal for a compaction that did not replace the context.
    /// Carried as an orchestration observation (`compaction_failed`) rather
    /// than `runFailed`: the run itself continues with the full transcript.
    /// A042: every committed compaction links to its predecessor (previous
    /// epoch, `0` for the first) and to the archive holding the pre-compaction
    /// transcript, as a typed observation next to `SessionCompacted`.
    fn emit_compaction_lineage(
        &self,
        command_kind: crate::compactor::CompactionCommandKindV1,
        command_id: &str,
        epoch: u64,
        predecessor_epoch: u64,
        archive_id: Option<&str>,
    ) {
        let sid = self.session_id.clone();
        let fields = compaction_lineage_fields(
            &sid,
            command_kind,
            command_id,
            epoch,
            predecessor_epoch,
            archive_id,
            self.compaction_lineage.segments.len(),
        );
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: sid.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("compaction-lineage-{command_id}"),
                kind: "compaction_lineage".to_string(),
                subject: sid.clone(),
                summary: format!("compaction epoch {epoch} follows epoch {predecessor_epoch}"),
                fields,
                created_at: now_iso(),
            },
        });
    }

    /// A043: typed outcome of a reactive provider-overflow recovery cycle.
    pub(crate) fn emit_overflow_recovery_outcome(
        &self,
        outcome: crate::overflow_recovery::OverflowRecoveryOutcome,
        error: &str,
    ) {
        let sid = self.session_id.clone();
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: sid.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("overflow-recovery-{seq}"),
                kind: "overflow_recovery".to_string(),
                subject: sid.clone(),
                summary: format!("context overflow recovery: {}", outcome.as_str()),
                fields: std::collections::HashMap::from([
                    ("sessionId".to_string(), sid.clone()),
                    ("outcome".to_string(), outcome.as_str().to_string()),
                    ("epoch".to_string(), self.compaction_epoch.to_string()),
                    ("error".to_string(), error.to_string()),
                ]),
                created_at: now_iso(),
            },
        });
    }

    fn emit_compaction_failed(
        &self,
        command_kind: crate::compactor::CompactionCommandKindV1,
        command_id: &str,
        reason: &str,
    ) {
        tracing::warn!(
            session_id = %self.session_id,
            tier = compaction_tier_label(command_kind),
            reason,
            "compaction failed; full transcript retained"
        );
        let sid = self.session_id.clone();
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: sid.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("compaction-failed-{command_id}"),
                kind: "compaction_failed".to_string(),
                subject: sid.clone(),
                summary: format!("compaction failed; context retained: {reason}"),
                fields: std::collections::HashMap::from([
                    ("sessionId".to_string(), sid.clone()),
                    ("commandId".to_string(), command_id.to_string()),
                    (
                        "tier".to_string(),
                        compaction_tier_label(command_kind).to_string(),
                    ),
                    ("epoch".to_string(), self.compaction_epoch.to_string()),
                    ("reason".to_string(), reason.to_string()),
                ]),
                created_at: now_iso(),
            },
        });
    }

    pub(super) fn emit_compaction_usage(&mut self) {
        let sid = self.session_id.clone();
        self.emit(|seq| ProtocolEvent::UsageUpdated {
            session_id: sid,
            seq,
            created_at: now_iso(),
            // Session totals, as in every `UsageUpdated`; the summary call is already in them.
            prompt_tokens: self.usage.prompt_tokens.min(i32::MAX as u64) as i32,
            completion_tokens: self.usage.completion_tokens.min(i32::MAX as u64) as i32,
            cost_usd: self.usage.cost_usd,
            context_tokens: self.usage.context_tokens as i32,
            context_percent: self.usage.context_percent(0),
            cache_read_tokens: self.usage.cache_read_tokens as i32,
            cache_creation_tokens: self.usage.cache_creation_tokens as i32,
            cost_known: self.usage.cost_is_known(),
            cost_billed: self.usage.cost_is_billed(),
        });
        // The summarizer is a real model call. If it pushes this session over
        // its ceiling, surface that immediately; the updated UsageAccount then
        // prevents every subsequent model or compaction call.
        if self.usage.exceeds_budget(self.budget_ceiling_usd) {
            self.emit_budget_exceeded();
        }
    }

    fn emit_budget_exceeded(&self) {
        let sid = self.session_id.clone();
        self.emit(|seq| ProtocolEvent::BudgetExceeded {
            session_id: sid,
            seq,
            created_at: now_iso(),
            scope: "session".into(),
            current_usd: self.usage.cost_usd,
            ceiling_usd: self.budget_ceiling_usd,
            hint: "raise the ceiling to continue".into(),
        });
    }

    pub fn set_system_prompt(&mut self, prompt: impl Into<String>) {
        self.transcript.push_system(prompt);
    }

    /// `rules`: give the engine the host's rendering of the user's active standing rules. It
    /// is asked before every request, with whether the history has been compacted, and its answer is
    /// placed right after the system block of that request only: it is never part of the transcript,
    /// so no summary can absorb or change it.
    pub fn set_standing_rules(
        &mut self,
        render: Arc<dyn Fn(bool) -> Option<String> + Send + Sync>,
    ) {
        self.standing_rules = Some(render);
    }

    /// `stable_prefix`: what the model must know about this session but another task in the same
    /// workspace would not share (date, folder, files present). Placed after the system block of every
    /// request, so the block itself is the same for both and a compaction cannot fold this away.
    pub fn set_session_context(&mut self, context: String) {
        self.session_context = Some(context);
    }

    /// Place the session context and then the standing rules into a request.
    pub(super) fn insert_session_overlays(
        &self,
        messages: &mut Vec<rightkit_agent_engine_protocol::TranscriptMessage>,
    ) {
        if let Some(context) = &self.session_context {
            super::engine_helpers::place_after_system_block(
                messages,
                "session-context",
                context.clone(),
            );
        }
        if let Some(rules) = self
            .standing_rules
            .as_ref()
            .and_then(|render| render(self.compaction_epoch > 0))
        {
            super::engine_helpers::place_after_system_block(messages, "standing-rules", rules);
        }
    }

    pub(super) fn add_triggered_skill_hint(
        &mut self,
        event: &str,
        enrich: impl FnOnce(&mut rightkit_agent_host_traits::TriggerContext),
    ) {
        let Some(hint) =
            triggered_skill_hint(&self.skill_dirs, &self.workspace_root, None, event, enrich)
        else {
            return;
        };
        // Emit each distinct hint at most once per transcript. This ran on
        // every UserPromptSubmit and every PreToolUse, appending a new pinned
        // System message each time: the model was told to `invoke_skill` (a
        // deferred tool, so a `tool_search` call first) on every turn, and
        // each appended system message mutated the provider's cached system
        // prefix.
        let already_hinted = self.transcript.messages().iter().any(|message| {
            matches!(
                message,
                rightkit_agent_engine_protocol::TranscriptMessage::System { content, .. } if *content == hint
            )
        });
        if already_hinted {
            return;
        }
        self.transcript.push_system(hint);
    }

    /// Seed prior conversation (rehydrated from the event log) as context so a
    /// resumed session continues where it left off. Appends after any system
    /// prompt that's already been set.
    pub fn seed_transcript(
        &mut self,
        messages: Vec<rightkit_agent_engine_protocol::TranscriptMessage>,
    ) {
        if messages.is_empty() {
            return;
        }
        for message in &messages {
            if let rightkit_agent_engine_protocol::TranscriptMessage::Tool {
                trust: Some(trust),
                ..
            } = message
            {
                if tool_dispatch::tool_result_carries_content(&trust.source) {
                    let provenance = self.restored_result_provenance(&trust.source);
                    self.content_provenance.absorb(provenance);
                }
            }
        }
        self.replies_seen += messages
            .iter()
            .filter(|message| {
                matches!(
                    message,
                    rightkit_agent_engine_protocol::TranscriptMessage::Assistant { .. }
                )
            })
            .count() as u64;
        self.transcript.extend_messages(messages);
    }

    /// Take the running turn out of the history, in this process and (by the mark a rewind
    /// leaves in the log) in one that continues the session. `false` when there is no message
    /// of the person's to take it back to.
    pub(super) fn withdraw_refused_turn(&mut self, session_id: &str) -> bool {
        let Some((position, created_at)) = self
            .transcript
            .messages()
            .iter()
            .enumerate()
            .rev()
            .find_map(|(position, message)| match message {
                rightkit_agent_engine_protocol::TranscriptMessage::User {
                    id,
                    created_at,
                    pinned: false,
                    ..
                } if !id.starts_with("nudge") => Some((position, created_at.clone())),
                _ => None,
            })
        else {
            return false;
        };
        // The nudges after it go too: each removal takes the last user message.
        while self.transcript.messages().len() > position {
            if self.transcript.trim_before_last_user().is_none() {
                break;
            }
        }
        self.forget_rewound_context();
        self.emit(|seq| ProtocolEvent::HumanSteeringInjected {
            session_id: session_id.to_string(),
            seq,
            created_at: rightkit_agent_engine_protocol::now_iso(),
            injected_by: "rewind".to_string(),
            content_preview: "left out: the provider refused this turn".to_string(),
            text: Some(serde_json::json!({"rewind": {"messageCreatedAt": created_at}}).to_string()),
        });
        true
    }

    /// Remove the last user message and everything after it from the transcript.
    /// Returns the text of the removed message, or None if there was nothing to rewind.
    pub fn trim_before_last_user(&mut self) -> Option<String> {
        let removed = self.transcript.trim_before_last_user()?;
        self.forget_rewound_context();
        Some(removed)
    }

    /// Rewind to an earlier user prompt: drop it and everything after it from
    /// the active context (see [`Transcript::trim_before_user_matching`]).
    pub fn trim_before_user_matching(
        &mut self,
        matches: impl Fn(&str) -> bool,
        nth_from_end: usize,
    ) -> Option<String> {
        let removed = self
            .transcript
            .trim_before_user_matching(matches, nth_from_end)?;
        self.forget_rewound_context();
        Some(removed)
    }

    /// Rewind that keeps what it removed: the chosen prompt and everything
    /// after it, for a later [`Self::restore_messages`].
    pub fn take_tail_before_user_matching(
        &mut self,
        matches: impl Fn(&str) -> bool,
        nth_from_end: usize,
    ) -> Option<Vec<TranscriptMessage>> {
        let removed = self
            .transcript
            .take_tail_from_user_matching(matches, nth_from_end)?;
        self.forget_rewound_context();
        Some(removed)
    }

    /// Put back messages a rewind removed (redo).
    pub fn restore_messages(&mut self, messages: Vec<TranscriptMessage>) {
        self.transcript.extend_messages(messages);
        self.forget_rewound_context();
    }

    /// After a rewind or redo, what was read and how full the context is no longer describe
    /// what the model sees.
    fn forget_rewound_context(&mut self) {
        self.read_cache.clear();
        // An inline image costs its image tokens, not its base64 read as text.
        let text = self.transcript.estimated_tokens_without_images();
        let images = self
            .transcript
            .inline_images()
            .saturating_mul(crate::compaction_policy::IMAGE_TOKEN_COST);
        let tokens = u64::from(text).saturating_add(images);
        self.usage.context_tokens = tokens;
        self.reset_pressure_from_rebuilt_context(tokens);
    }

    pub(super) fn emit(&self, make: impl FnOnce(i64) -> ProtocolEvent) {
        self.conduit.emit(make);
    }

    /// Emit the per-response `turnUsage` event. Provider adapters normalize
    /// `prompt` to EXCLUDE cached input, so the full prompt is
    /// `prompt + cache_read + cache_creation`. The context occupied after the
    /// call is that plus the output, measured against the active model window.
    pub(super) fn emit_turn_usage(
        &self,
        sid: &str,
        prompt: u32,
        cache_read: u32,
        cache_creation: u32,
        output: u32,
        reasoning: u32,
        ttft_ms: Option<u64>,
        total_ms: Option<u64>,
        rate_limit: Option<rightkit_agent_engine_protocol::event::RateLimitObserved>,
    ) {
        let cache_ttl_ms = self
            .prompt_cache_break
            .remaining_ttl_ms(super::prompt_cache_plumbing::now_ms());
        let input_total = prompt as i64 + cache_read as i64 + cache_creation as i64;
        let window = self.usage.window_tokens as i64;
        let used = input_total + output as i64;
        let pct = if window > 0 {
            ((used as f64 / window as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        let session_id = sid.to_string();
        let provider = self.llm.message_origin().map(|origin| origin.provider);
        self.emit(|seq| ProtocolEvent::TurnUsage {
            session_id,
            seq,
            created_at: now_iso(),
            input_tokens: input_total,
            cached_input_tokens: cache_read as i64,
            cache_creation_tokens: cache_creation as i64,
            output_tokens: output as i64,
            reasoning_tokens: reasoning as i64,
            context_window: window,
            context_used_tokens: used,
            context_used_pct: pct,
            cache_hit_pct: crate::usage::cache_hit_rate_pct(
                u64::from(prompt),
                u64::from(cache_read),
                u64::from(cache_creation),
            ),
            session_cache_hit_pct: self.usage.cache_hit_rate_pct(),
            ttft_ms,
            total_ms,
            rate_limit,
            cache_ttl_ms,
            provider,
        });
    }
}

/// `true` when a replacement of `after` tokens is a strict reduction of the
/// `before` context. Equal or larger replacements are no-gain.
fn compaction_reduces_tokens(before: u64, after: u64) -> bool {
    after < before
}

/// Clears the one-shot `/compact` focus text from the shared summarizer when dropped, so a
/// compaction that is cancelled part-way does not leave it steering the next automatic one.
struct ClearCompactionInstructions(Arc<dyn crate::compactor::FallibleSummarizer>);

impl Drop for ClearCompactionInstructions {
    fn drop(&mut self) {
        self.0.set_instructions(None);
    }
}

/// `wait`'s answer, or nothing once the turn is stopped. A wait that watches the stop itself is read
/// first, so it can clean up after itself.
pub(in crate::engine) async fn until_stopped<F: std::future::Future>(
    interrupt: Option<tokio::sync::watch::Receiver<bool>>,
    wait: F,
) -> Option<F::Output> {
    let stopped = async move {
        match interrupt {
            Some(rx) => crate::engine::engine_loop::wait_for_interrupt_signal(rx).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        biased;
        answer = wait => Some(answer),
        () = stopped => None,
    }
}

struct StoppableQuestioner {
    inner: Arc<dyn rightkit_agent_coding_tools::UserQuestioner>,
    interrupt: Option<tokio::sync::watch::Receiver<bool>>,
}

impl rightkit_agent_coding_tools::UserQuestioner for StoppableQuestioner {
    fn supports_sandbox_grants(&self) -> bool {
        self.inner.supports_sandbox_grants()
    }

    fn ask(
        &self,
        questions: serde_json::Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<serde_json::Value, String>> + Send>,
    > {
        let answer = self.inner.ask(questions);
        let interrupt = self.interrupt.clone();
        Box::pin(async move {
            until_stopped(interrupt, answer)
                .await
                .unwrap_or_else(|| Err("question cancelled: turn interrupted".to_string()))
        })
    }
}

struct StoppablePlanExit {
    inner: Arc<dyn rightkit_agent_coding_tools::PlanExit>,
    interrupt: Option<tokio::sync::watch::Receiver<bool>>,
}

impl rightkit_agent_coding_tools::PlanExit for StoppablePlanExit {
    fn present(
        &self,
        plan: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, String>> + Send>> {
        let decision = self.inner.present(plan);
        let interrupt = self.interrupt.clone();
        Box::pin(async move {
            until_stopped(interrupt, decision)
                .await
                .unwrap_or_else(|| Err("plan approval cancelled: turn interrupted".to_string()))
        })
    }

    fn take_context_reset(&self) -> Option<String> {
        self.inner.take_context_reset()
    }

    fn context_reset_pending(&self) -> bool {
        self.inner.context_reset_pending()
    }
}

/// `work`, unless the turn is stopped first: then it is dropped, and never polled when the stop was
/// already there, so it starts nothing.
pub(in crate::engine) async fn unless_stopped<F: std::future::Future>(
    interrupt: Option<tokio::sync::watch::Receiver<bool>>,
    work: F,
) -> Option<F::Output> {
    let Some(rx) = interrupt else {
        return Some(work.await);
    };
    tokio::select! {
        biased;
        () = crate::engine::engine_loop::wait_for_interrupt_signal(rx) => None,
        output = work => Some(output),
    }
}
