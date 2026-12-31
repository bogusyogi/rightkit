use super::*;
pub(crate) use rightkit_agent_server_live::live_session::touch_session;

pub use rightkit_agent_server_contract::Attachment;

#[derive(Deserialize)]
pub struct PostMessage {
    pub text: String,
    /// Whether this caller can answer sandbox grant questions. Omitted API
    /// messages preserve the current setting; interactive sessions start true.
    #[serde(default, rename = "sandboxGrantPrompts")]
    pub sandbox_grant_prompts: Option<bool>,
    #[serde(default)]
    pub nonce: Option<String>,
    #[serde(default)]
    pub attachments: Option<Vec<Attachment>>,
    /// Committed uploads (`POST /attachment-uploads`), added after `attachments`.
    #[serde(default, rename = "uploadIds")]
    pub upload_ids: Vec<String>,
    /// Durable, metadata-only references shown beside the user turn after a
    /// restart. Binary image bytes continue to use `attachments`; this field
    /// mirrors the desktop's typed `ReferenceMeta[]` contract.
    #[serde(default)]
    pub references: Vec<rightkit_agent_engine_protocol::ReferenceMeta>,
    /// Active workspace for the session. Sent so that a session auto-created on
    /// its first message (e.g. the "Default session") binds to the real
    /// workspace instead of an empty root — otherwise file edits silently no-op
    /// and approval cards can't render a diff.
    #[serde(default, rename = "workspaceRoot")]
    pub workspace_root: Option<String>,
    #[serde(default, rename = "clientId")]
    pub client_id: Option<String>,
}

#[derive(Deserialize)]
pub struct AfterQuery {
    #[serde(default)]
    pub after: i64,
    // optional kind filter, e.g. ?kind=assistantDelta
    #[serde(default)]
    pub kind: Option<String>,
    /// Backwards scrollback paging: return the page of events immediately
    /// *before* this seq instead of everything after `after`. A TUI scrolling
    /// up past its retained window sends the lowest seq it still holds.
    ///
    /// Mutually exclusive with `after` in practice; when both are supplied
    /// this wins, because asking for a bounded page backwards is the more
    /// specific request.
    #[serde(default)]
    pub before: Option<i64>,
    /// Maximum rows to return. Absent means unbounded, preserved so existing
    /// clients that page by cursor alone keep working; a scrollback client
    /// always sends one.
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct WorkspaceQuery {
    #[serde(default)]
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuery {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub workspace_root: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestrateBody {
    pub goal: String,
    /// Preview the plan (who would do what) without spawning any agents.
    #[serde(default)]
    pub dry_run: bool,
    /// What the human actually typed, when the goal is an expansion of it.
    ///
    /// `/audit` expands to a ~1kB instruction block. Recording that block as
    /// the user's message makes the transcript read like the agent talking to
    /// itself; recording the label keeps it honest and readable. Falls back to
    /// the goal when absent (a plain API caller has no separate label).
    #[serde(default)]
    pub request_label: Option<String>,
    /// Durable idempotency key (CR3 #57). A retry with the same nonce and body
    /// replays the original response instead of starting a second run.
    #[serde(default)]
    pub nonce: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveApproval {
    pub tool_call_id: String,
    pub approved: bool,
    /// Structured Codex-compatible decision; `approved` remains accepted for
    /// older clients and is used when this is absent.
    #[serde(default)]
    pub decision: Option<rightkit_agent_engine_protocol::ReviewDecision>,
    #[serde(default)]
    pub request_id: Option<String>,
    /// Keep this answer for later calls: `"session"` (the rest of this chat, the same grant the
    /// terminal's "for this session" adds) or `"project"` (a standing rule for this workspace, the
    /// same rule the terminal's "always" adds). Only an approval can be remembered.
    #[serde(default)]
    pub remember: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerQuestion {
    pub question_id: String,
    /// Answers payload, typically `{header: answer}` (answer = string or array).
    pub answers: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvePlan {
    pub plan_id: String,
    pub approved: bool,
    /// With `approved`: also drop the earlier conversation from the model's context and continue
    /// from the plan alone ("approve and clear context").
    #[serde(default)]
    pub clear_context: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchSession {
    pub title: Option<String>,
    pub tags: Option<Vec<String>>,
    pub model: Option<String>,
    /// Explicit provider route pin for the legacy/dynamic route path.
    /// Mutually exclusive with `inferenceSelection`; see CreateSession.
    pub provider_id: Option<String>,
    /// Reasoning effort (`low`/`medium`/`high`) for the session route.
    pub effort: Option<String>,
    pub inference_selection: Option<crate::inference_runtime::InferenceSelection>,
    pub status: Option<String>,
    pub driver_kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetGoal {
    pub text: String,
    /// Optional token budget for the F2 continuation loop (0 = unbounded by tokens).
    #[serde(default)]
    pub budget_tokens: i64,
    /// Optional USD budget for the F2 continuation loop (0 = unbounded by cost).
    #[serde(default)]
    pub budget_usd: f64,
    /// Durable idempotency key (CR3 #57). A retry with the same nonce and body
    /// replays the original response instead of resetting the goal again.
    #[serde(default)]
    pub nonce: Option<String>,
}

pub(crate) fn session_row(s: &LiveSession) -> serde_json::Value {
    let title = lock_recover(&s.title, "session.title").clone();
    // Route publication holds the model guard until provider & effort move.
    // Retain the same guard while reading the tuple so API/TUI snapshots
    // cannot combine fields from opposite sides of a committed update.
    let (model, provider_id, effort) = {
        let model = lock_recover(&s.model, "session.model");
        (
            model.clone(),
            lock_recover(&s.provider_id, "session.provider_id").clone(),
            lock_recover(&s.effort, "session.effort").clone(),
        )
    };
    let updated_at = lock_recover(&s.updated_at, "session.updated_at").clone();
    let spec_id = lock_recover(&s.spec_id, "session.spec_id").clone();
    // `None` covers both "no usage yet" and "active model's pricing is
    // unknown" — either way costUsd must be null, never a guessed number or 0.
    let cost_usd = *lock_recover(&s.cost_usd, "session.cost_usd");
    let has_history = lock_recover(&s.transcript, "session.transcript")
        .iter()
        .any(|message| {
            matches!(
                message,
                TranscriptMessage::User { .. } | TranscriptMessage::Compact { .. }
            )
        });
    serde_json::json!({
        "id": s.id,
        "title": title,
        "model": model,
        "inferenceSelection": lock_recover(&s.inference_selection, "session.inference_selection").clone(),
        "workspaceRoot": api_workspace_root(&s.workspace_root),
        "createdAt": s.created_at,
        "updatedAt": updated_at,
        "hasHistory": has_history,
        "turnActive": s.live_turn_handle.is_active(),
        // Surface the agent tree for live sessions too (not just dormant ones),
        // so the conductor → sub-agent relationship is visible while running.
        "role": s.role,
        "parentSessionId": s.parent_session_id,
        "forkedFromSessionId": s.forked_from_session_id,
        "allowedTools": s.allowed_tools,
        "disallowedTools": s.disallowed_tools,
        "toolset": s.toolset,
        "activeSkills": s.active_skills,
        "executionBackend": s.execution_backend,
        "executionWorkspaceId": s.execution_workspace_id,
        "executionNetworkProfile": s.execution_network_profile,
        "driverKind": *lock_recover(&s.driver_kind, "session.driver_kind"),
        "mcpChannel": s.mcp_channel,
        "specId": spec_id,
        // Runtime status: running only while a turn is active (sessions rule 7).
        "status": if s.live_turn_handle.is_active() { "running" } else { "idle" },
        "workspaceTrust": workspace_trust_label(s.workspace_trust),
        "effort": effort,
        "providerId": provider_id,
        "thinkingBudgetTokens": s.thinking_budget_tokens,
        "disableThinking": s.disable_thinking,
        "safeMode": s.safe_mode,
        "permissionMode": crate::api_permissions::live_session_permission_mode_wire(s),
        // Tags are set via PATCH which persists to storage; live sessions have none by default.
        "tags": [],
        // Cumulative session spend in USD, or null when unpriced/not-yet-known.
        "costUsd": cost_usd,
        // True when that figure is the provider's own charge, not a price-table estimate.
        "costBilled": s.cost_billed.load(std::sync::atomic::Ordering::Relaxed),
    })
}

// ── Router ────────────────────────────────────────────────────────────────────
