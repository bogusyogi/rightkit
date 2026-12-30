use super::*;
use std::collections::BTreeMap;

const MAX_ENVIRONMENT_SNAPSHOT_BYTES: usize = 4096;
const MAX_GIT_STATUS_LINES: usize = 40;

pub(crate) fn build_session_environment_snapshot(workspace_root: &str) -> Option<String> {
    session_start_snapshot_block(std::path::Path::new(workspace_root))
}

/// What does not change for the life of a session and so may sit in the cached prompt prefix (sessions
/// contract rule 39): whether anyone is attached to answer an approval (fixed by the channel that started the
/// session) and the per-turn iteration budget (SURF-09). The permission mode and the shell sandbox can change
/// during a session, so they are not here: `session_state_note` puts them in the reminder of a user turn when
/// they differ from what the model was last told.
///
/// With host option `posture_states_limits` the iteration line says how a read-only round is charged, and a
/// session with a wall-clock limit (`wall_clock_limit_s`, a scheduled run's `max_seconds`) is told the limit.
pub(crate) fn session_posture_block(
    mcp_channel: &str,
    max_iterations: usize,
    wall_clock_limit_s: Option<u64>,
) -> String {
    posture_block_text(
        mcp_channel,
        max_iterations,
        wall_clock_limit_s,
        crate::host_options::posture_states_limits(),
        crate::harness_options::short_system(),
    )
}

/// The value of [`round_limit`] for a turn without one.
pub(crate) const NO_ROUND_LIMIT: u32 = u32::MAX;
/// A sub-agent has nobody watching its rounds, so it keeps a limit when none is set.
const SUBAGENT_ROUNDS: u32 = 100;

/// The model rounds a turn may take. `0` is "no limit": as in Codex, OpenCode and Pi, a turn ends
/// when the model is done, on the spending limit, or on the no-progress limits.
pub(crate) fn round_limit(configured: u32, subagent: bool) -> u32 {
    match (configured, subagent) {
        (0, false) => NO_ROUND_LIMIT,
        (0, true) => SUBAGENT_ROUNDS,
        (set, _) => set,
    }
}

/// [`session_posture_block`] with the host option passed in.
fn posture_block_text(
    mcp_channel: &str,
    max_iterations: usize,
    wall_clock_limit_s: Option<u64>,
    states_limits: bool,
    short: bool,
) -> String {
    if short {
        return short_posture_block_text(
            mcp_channel,
            max_iterations,
            wall_clock_limit_s.filter(|_| states_limits),
            states_limits,
        );
    }
    let attached = if matches!(mcp_channel, "schedule" | "webhook") {
        "no person is attached to this session; a call that needs approval is denied at once as `unattended` and you are told, an `ask_user` question is declined, and a plan cannot be approved"
    } else {
        "a person is normally attached; a call that needs approval waits for them, and when nobody is attached it is denied at once as `unattended`"
    };
    let rounds = if max_iterations >= NO_ROUND_LIMIT as usize {
        String::new()
    } else {
        let charge = if states_limits {
            ", where a round that only runs read-only tools and writes no text counts as a quarter"
        } else {
            ""
        };
        format!("\nIteration budget: at most {max_iterations} model rounds per turn{charge}; the turn stops when it is spent, so plan the work to fit.")
    };
    if states_limits {
        let time_limit = wall_clock_limit_s
            .map(|seconds| {
                format!(
                    "\nTime limit: this run is stopped {} after it starts, whatever it is doing; the reminder at the end of a user message says how long the session has run, so finish or report before the limit.",
                    duration_phrase(seconds)
                )
            })
            .unwrap_or_default();
        return format!(
            "<session_posture>\nApproval: {attached}.{rounds}{time_limit}\nThe permission mode and the shell sandbox (and whether it allows network) are stated in a `Session state` line of the system reminder at the end of a user message, the first time and again whenever they change.\n</session_posture>"
        );
    }
    format!(
        "<session_posture>\nApproval: {attached}.{rounds}\nThe permission mode and the shell sandbox (and whether it allows network) are stated in a `Session state` line of the system reminder at the end of a user message, the first time and again whenever they change.\n</session_posture>"
    )
}

/// `short_system`: the same facts as [`posture_block_text`], each said once.
fn short_posture_block_text(
    mcp_channel: &str,
    max_iterations: usize,
    wall_clock_limit_s: Option<u64>,
    quarter_rounds: bool,
) -> String {
    let approval = if matches!(mcp_channel, "schedule" | "webhook") {
        "No person is attached: a call that needs approval is denied at once as `unattended`, `ask_user` is declined and a plan cannot be approved."
    } else {
        "A call that needs approval waits for the person; with nobody attached it is denied at once as `unattended`."
    };
    let rounds = if max_iterations >= NO_ROUND_LIMIT as usize {
        String::new()
    } else {
        let quarter = if quarter_rounds {
            " (one that only reads and writes no text counts as a quarter)"
        } else {
            ""
        };
        format!(" A turn has at most {max_iterations} model rounds{quarter}.")
    };
    let time_limit = wall_clock_limit_s
        .map(|seconds| {
            format!(
                " The run is stopped {} after it starts: finish or report before that.",
                duration_phrase(seconds)
            )
        })
        .unwrap_or_default();
    format!(
        "<session_posture>\n{approval}{rounds}{time_limit} The permission mode and shell sandbox are in the `Session state` line of a user message's system reminder, and again when they change.\n</session_posture>"
    )
}

/// `seconds` as the posture and the reminder state it: "45 s", "5 min", "5 min 30 s", "1 h 5 min".
fn duration_phrase(seconds: u64) -> String {
    let (hours, minutes, secs) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    match (hours, minutes, secs) {
        (0, 0, s) => format!("{s} s"),
        (0, m, 0) => format!("{m} min"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, 0, _) => format!("{h} h"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// The sandbox line of the session state: the tier and what it means for network.
fn sandbox_phrase(tier: rightkit_agent_policy::SandboxTier) -> &'static str {
    match tier {
        rightkit_agent_policy::SandboxTier::Disabled => {
            "none (no OS confinement; network is allowed)"
        }
        rightkit_agent_policy::SandboxTier::WorkspaceWrite => {
            "workspace-write (writes only inside the workspace; network is allowed)"
        }
        rightkit_agent_policy::SandboxTier::Strict => {
            "strict (writes only inside the workspace; network is blocked)"
        }
    }
}

/// The `Session state` line as it reads now, whatever the model was last told (it records nothing). It names
/// the permission mode and the shell sandbox now in force; both can change mid-session, so they ride in the
/// turn's reminder (appended to the latest user message) and never in the cached prefix.
pub(crate) fn session_state_text(live: &crate::api::LiveSession) -> Option<String> {
    let mode = *live.permission_mode_tx.as_ref()?.borrow();
    let tier = crate::api_health::effective_sandbox_tier_for_session(&live.workspace_root, mode);
    Some(format!(
        "Session state: permission mode {}; shell sandbox {}.",
        mode.wire_name(),
        sandbox_phrase(tier)
    ))
}

/// The config key that holds what each user turn told the model as session state: `{"last": <the state
/// line last told>, "turns": {<user event created_at>: <the text told with that turn>}}`, as a JSON string.
pub(crate) const TOLD_SESSION_STATE_KEY: &str = "toldSessionState";

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct ToldSessionState {
    #[serde(default)]
    pub(crate) last: Option<String>,
    #[serde(default)]
    pub(crate) turns: BTreeMap<String, String>,
}

impl ToldSessionState {
    /// The record stored in a session's `config_json`, or an empty one.
    pub(crate) fn from_config_json(config_json: &str) -> Self {
        serde_json::from_str::<serde_json::Value>(config_json)
            .ok()
            .and_then(|config| {
                config
                    .get(TOLD_SESSION_STATE_KEY)
                    .and_then(serde_json::Value::as_str)
                    .and_then(|raw| serde_json::from_str(raw).ok())
            })
            .unwrap_or_default()
    }
}

fn told_session_states(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, ToldSessionState>> {
    static TOLD: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, ToldSessionState>>,
    > = std::sync::OnceLock::new();
    TOLD.get_or_init(Default::default)
}

/// Load what a resumed session told the model before, so this process re-tells the state only when it differs
/// and rebuilds earlier turns with the line they carried.
pub(crate) fn seed_told_session_state(session_id: &str, told: ToldSessionState) {
    told_session_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .entry(session_id.to_string())
        .or_insert(told);
}

/// Drop what a session that ended told the model. A resume loads it again from the stored session.
pub(crate) fn forget_told_session_state(session_id: &str) {
    told_session_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(session_id);
}

/// The `Session state` text for the user turn sent at `created_at`, or `None` when it is what the model was last
/// told for this session. The first time a session tells it, the start-of-session git snapshot rides along. What
/// was told is kept with the session (`TOLD_SESSION_STATE_KEY`), so a resumed process rebuilds the turn byte for
/// byte and does not tell an unchanged state again.
pub(crate) fn session_state_note(
    live: &crate::api::LiveSession,
    session_id: &str,
    user_seq: i64,
) -> Option<String> {
    let note = session_state_text(live)?;
    // The git snapshot runs a subprocess, so it is taken outside the lock every session shares.
    let first_turn = !told_session_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(session_id)
        .is_some_and(|told| told.last.is_some());
    let snapshot =
        first_turn.then(|| session_git_snapshot_text(std::path::Path::new(&live.workspace_root)));
    let told_text;
    {
        let mut all = told_session_states()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let told = all.entry(session_id.to_string()).or_default();
        if told.last.as_deref() == Some(note.as_str()) {
            return None;
        }
        told_text = if told.last.is_none() {
            let snapshot = snapshot.unwrap_or_else(|| {
                session_git_snapshot_text(std::path::Path::new(&live.workspace_root))
            });
            format!("{note}\n\n<session_start_git>\n{snapshot}\n</session_start_git>")
        } else {
            note.clone()
        };
        told.last = Some(note);
        told.turns
            .insert(told_turn_key(user_seq), told_text.clone());
    }
    persist_told_session_state(live.storage.clone(), session_id);
    Some(told_text)
}

/// Write the session's told-state record. The write reads the record when it runs, under the storage lock, so the
/// last write holds the latest record whatever order the writes run in.
fn persist_told_session_state(storage: Option<crate::api::SharedStorage>, session_id: &str) {
    let (Some(storage), Ok(runtime)) = (storage, tokio::runtime::Handle::try_current()) else {
        return;
    };
    let session_id = session_id.to_string();
    runtime.spawn_blocking(move || {
        let store = storage.blocking_lock();
        let Some(raw) = told_session_states()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&session_id)
            .and_then(|told| serde_json::to_string(told).ok())
        else {
            return;
        };
        if let Err(error) = store.update_session_config_string(
            &session_id,
            TOLD_SESSION_STATE_KEY,
            Some(&raw),
            &now_iso(),
        ) {
            tracing::warn!(session_id = %session_id, error = ?error, "the told session state was not stored");
        }
    });
}

/// The state text a resumed session told with the user turn sent at `created_at`, if any.
/// The told-state record keys a turn by its user event's sequence number, which is unique within the session.
/// Records written before that keyed by the turn's timestamp, which two turns in the same second share; those are
/// still read when no sequence key is present.
fn told_turn_key(user_seq: i64) -> String {
    format!("seq:{user_seq}")
}

/// The state text told with the session's first user turn (the one carrying the start-of-session git
/// snapshot), if this process holds it. A forked child states the same bytes on its first turn.
pub(crate) fn first_told_session_state(session_id: &str) -> Option<String> {
    told_session_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(session_id)
        .and_then(|told| {
            told.turns
                .iter()
                .filter_map(|(key, text)| {
                    let seq = key.strip_prefix("seq:")?.parse::<i64>().ok()?;
                    Some((seq, text))
                })
                .min_by_key(|(seq, _)| *seq)
                .map(|(_, text)| text.clone())
        })
}

pub(crate) fn told_session_state_at(
    session_id: &str,
    user_seq: i64,
    created_at: &str,
) -> Option<String> {
    told_session_states()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(session_id)
        .and_then(|told| {
            told.turns
                .get(&told_turn_key(user_seq))
                .or_else(|| told.turns.get(created_at))
                .cloned()
        })
}

pub(crate) fn session_start_snapshot_block(workspace: &std::path::Path) -> Option<String> {
    let mut lines = vec![
        "<session_start_snapshot>".to_string(),
        format!("Workspace root: {}", workspace.display()),
    ];

    let manifests = workspace_manifests(workspace);
    if manifests.is_empty() {
        lines.push("Workspace manifests: none found at workspace root".to_string());
    } else {
        lines.push(format!("Workspace manifests: {}", manifests.join(", ")));
    }

    lines.push(format!("Operating system: {}", std::env::consts::OS));

    // Turn-zero environment snapshot (codex ENVIRONMENT_CONTEXT port), refreshed
    // on cwd change via `refresh_environment_context_on_cwd_change`.
    let env_context = EnvironmentContextState::turn_zero(workspace, resolved_shell()).render();
    lines.push(env_context);

    lines.push("</session_start_snapshot>".to_string());

    let block = cap_snapshot_block(lines.join("\n"), MAX_ENVIRONMENT_SNAPSHOT_BYTES);
    Some(block)
}

/// The git branch and status lines for the first user turn of a session. They change with the work, so they
/// ride in the reminder of that turn and never in the cached system block.
fn session_git_snapshot_text(workspace: &std::path::Path) -> String {
    let mut lines = Vec::new();
    match rightkit_agent_coding_tools::git_read::workspace_snapshot(workspace, MAX_GIT_STATUS_LINES)
    {
        Some(snapshot) => {
            lines.push(format!("Git branch: {}", snapshot.branch));
            // The engine's own state-folder files (sentinel journal, project config) appear after the
            // first run in a workspace. They say nothing about the user's work, and listing them rewrote
            // this cached system block, so the first request of every later process missed the cache.
            let state_prefix = format!("{}/", rightkit_agent_config::state_dir_name());
            let status_lines: Vec<String> = snapshot
                .status_lines
                .into_iter()
                .filter(|line| {
                    !line.get(3..).is_some_and(|path| {
                        path.trim()
                            .trim_matches('"')
                            .starts_with(state_prefix.as_str())
                    })
                })
                .collect();
            if status_lines.is_empty() {
                lines.push("Git status: clean".to_string());
            } else {
                lines.push("Git status:".to_string());
                lines.extend(status_lines.into_iter().map(|line| format!("- {line}")));
                if snapshot.truncated {
                    lines.push("- [git status truncated]".to_string());
                }
            }
        }
        None => {
            lines.push("Git branch: unavailable".to_string());
            lines.push("Git status: unavailable".to_string());
        }
    }
    cap_text_block(lines.join("\n"), MAX_ENVIRONMENT_SNAPSHOT_BYTES)
}

/// Cut `text` to `max` bytes on a char boundary, without any closing tag.
fn cap_text_block(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut cut = max;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[git snapshot truncated]");
    }
    text
}

/// Cut `block` to `max` bytes on a char boundary (a multibyte file name straddling the cap
/// panicked `String::truncate`) and close the tag.
fn cap_snapshot_block(mut block: String, max: usize) -> String {
    if block.len() > max {
        let mut cut = max;
        while !block.is_char_boundary(cut) {
            cut -= 1;
        }
        block.truncate(cut);
        block.push_str("\n[session start snapshot truncated]\n</session_start_snapshot>");
    }
    block
}

fn workspace_manifests(workspace: &std::path::Path) -> Vec<&'static str> {
    [
        "Cargo.toml",
        "Cargo.lock",
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "tsconfig.json",
        "vite.config.ts",
    ]
    .into_iter()
    .filter(|name| workspace.join(name).exists())
    .collect()
}

pub(crate) const MAX_INSTINCT_BYTES: usize = 2048;

pub(crate) fn instinct_guidance_block(state: &DaemonState) -> Option<String> {
    let rules = state.active_instinct_rules();
    let rule_refs = rules.iter().map(String::as_str).collect::<Vec<_>>();
    instinct_block_from_rules(&rule_refs)
}

/// Build the bounded (<= ~`MAX_INSTINCT_BYTES`) system-prompt block from active
/// instinct rules. Pure over its input so the cap logic is unit-testable
/// without constructing a `DaemonState`.
pub(crate) fn instinct_block_from_rules(rules: &[&str]) -> Option<String> {
    if rules.is_empty() {
        return None;
    }
    let mut block = String::from("Approved instincts — apply these learned preferences:\n");
    let fitting = instinct_rules_within_cap(rules);
    for rule in &rules[..fitting] {
        block.push_str(&format!("- {rule}\n"));
    }
    if fitting < rules.len() {
        block.push_str("- [instinct list truncated]\n");
    }
    Some(block)
}

/// How many of `rules`, in order, fit the instinct block cap. The rest are cut off.
pub(crate) fn instinct_rules_within_cap(rules: &[&str]) -> usize {
    let mut used = "Approved instincts — apply these learned preferences:\n".len();
    for (index, rule) in rules.iter().enumerate() {
        let line = format!("- {rule}\n");
        if used + line.len() > MAX_INSTINCT_BYTES {
            return index;
        }
        used += line.len();
    }
    rules.len()
}

pub(crate) fn dynamic_user_turn_reminder(learned_lessons: &[String]) -> String {
    user_turn_reminder_at(&now_iso(), learned_lessons)
}

/// The reminder appended to a user turn sent at `created_at`. Keyed to the user
/// event's own timestamp, so a resumed session rebuilds the byte-identical turn
/// the provider already cached (see `rehydrate_engine_context`).
pub(crate) fn user_turn_reminder_at(created_at: &str, learned_lessons: &[String]) -> String {
    user_turn_reminder_with_state_at(created_at, learned_lessons, None)
}

/// [`user_turn_reminder_at`] with the session-state line (`session_state_note`) when the model is to be told it.
pub(crate) fn user_turn_reminder_with_state_at(
    created_at: &str,
    learned_lessons: &[String],
    session_state: Option<&str>,
) -> String {
    let mut sections = vec![format!("Current UTC time: {created_at}")];
    if let Some(state) = session_state {
        sections.push(state.to_string());
    }
    if !learned_lessons.is_empty() {
        let mut block = String::from("Lessons learned from past runs - apply them:");
        for lesson in learned_lessons {
            block.push_str(&format!("\n- {lesson}"));
        }
        sections.push(block);
    }
    crate::api_sessions::rewind::wrap_system_reminder(&sections.join("\n\n"))
}

/// Plain user text with its reminder appended; the text is never read as content parts.
pub(crate) fn decorate_user_text_with_system_reminder(text: &str, reminder: &str) -> String {
    let reminder = reminder.trim();
    if reminder.is_empty() {
        return text.to_string();
    }
    format!("{text}\n\n{reminder}")
}

/// Stored payloads: a JSON array of content parts gets the reminder as an extra text part.
pub(crate) fn decorate_user_payload_with_system_reminder(payload: &str, reminder: &str) -> String {
    let reminder = reminder.trim();
    if reminder.is_empty() {
        return payload.to_string();
    }

    if let Some(mut parts) = content_parts(payload) {
        parts.push(serde_json::json!({
            "type": "text",
            "text": format!("\n\n{reminder}")
        }));
        if let Ok(serialized) = serde_json::to_string(&parts) {
            return serialized;
        }
    }

    format!("{payload}\n\n{reminder}")
}

/// The content parts of a message with attachments: a JSON array of objects that each name a
/// `type`. Any other text, including text that happens to be a JSON array, is `None`.
fn content_parts(payload: &str) -> Option<Vec<serde_json::Value>> {
    if !payload.trim_start().starts_with('[') {
        return None;
    }
    let parts = serde_json::from_str::<Vec<serde_json::Value>>(payload).ok()?;
    let typed = |part: &serde_json::Value| part.get("type").is_some_and(|kind| kind.is_string());
    (!parts.is_empty() && parts.iter().all(typed)).then_some(parts)
}

pub(crate) fn remote_channel_engine_payload(
    text: &str,
    trust: &TrustEnvelope,
    reminder: &str,
) -> String {
    decorate_user_text_with_system_reminder(&trust.boundary_wrapped_content(text), reminder)
}

/// `text` may be the content parts of a message with images, which must stay a JSON array.
pub(crate) fn direct_message_engine_payload(
    text: &str,
    trust: &TrustEnvelope,
    reminder: &str,
) -> String {
    decorate_user_payload_with_system_reminder(&trust.boundary_wrapped_content(text), reminder)
}

// ── Slash commands ────────────────────────────────────────────────────────────

pub(crate) async fn execute_daemon_command(
    state: &DaemonState,
    cmd: &SlashCommand,
    active_session_id: Option<&str>,
) -> Option<CommandResult> {
    match cmd.name.as_str() {
        "status" => Some(command_status(state, active_session_id)),
        "context" => Some(command_context(state, &cmd.args)),
        "caps" => Some(command_caps()),
        "doctor" => Some(command_doctor()),
        "permissions" => Some(render_permissions_command(
            state,
            &cmd.args,
            active_session_id,
        )),
        "instructions" => Some(command_instructions(&cmd.args)),
        "diff" => Some(command_diff(&cmd.args).await),
        "export" => Some(command_export(state, &cmd.args, active_session_id).await),
        "summary" => Some(command_summary(state, &cmd.args, active_session_id).await),
        "handoff" | "bridge" | "ide" | "desktop" | "mobile" | "teleport" => {
            Some(command_handoff(state, &cmd.args, active_session_id).await)
        }
        "mcp" => Some(command_mcp(state, &cmd.args).await),
        "browser-consent" if crate::host_options::browser_consent_routes() => {
            Some(crate::api_browser_consent::command_browser_consent(&cmd.args).await)
        }
        "plugin" | "plugins" => Some(command_plugins(state, &cmd.args, active_session_id).await),
        "teams" => Some(render_teams_command(state)),
        "messages" => Some(render_messages_command(state)),
        "usage" => Some(command_usage(state, &cmd.args, active_session_id).await),
        "schedules" => Some(command_schedules(&cmd.args)),
        "skills" => Some(command_skills(state)),
        "spec" => Some(command_spec(state, &cmd.args, active_session_id).await),
        "memory" => Some(render_memory_command(state, &cmd.args).await),
        "model" => Some(command_model(state, &cmd.args, active_session_id).await),
        // Same canonical route authority as `model` — effort-only updates
        // preserve committed model/provider inside `update_session_effort`,
        // never a second writer (see `command_effort` in
        // `api_slash_session_commands.rs`).
        "effort" => Some(command_effort(state, &cmd.args, active_session_id).await),
        "tasks" => Some(command_tasks(&cmd.args)),
        "benchmarks" => Some(command_benchmarks(state).await),
        "terminal-bench" | "tbench" => Some(command_terminal_bench(state, &cmd.args).await),
        // Wave 25: commands that read or change one chat from what the daemon already holds
        // (`api_slash_local_commands.rs`). `/title` and `/subagents` arrive here as `rename` and `agents`.
        "rename" => Some(crate::api::command_rename(state, &cmd.args, active_session_id).await),
        "agents" => Some(crate::api::command_agents(state, active_session_id).await),
        "reload" => Some(crate::api::command_reload(state, active_session_id).await),
        "clone" => Some(crate::api::command_clone(state, active_session_id).await),
        "recap" => Some(crate::api::command_recap(state, active_session_id).await),
        "skill-doctor" => Some(crate::api::command_skill_doctor(state, active_session_id).await),
        "pwd" => Some(crate::api::command_pwd(state, active_session_id).await),
        "statusline" => Some(crate::api::command_statusline(state, active_session_id).await),
        "experimental" => Some(crate::api::command_experimental(state, active_session_id).await),
        "debug-config" => Some(crate::api::command_debug_config(state, active_session_id).await),
        "warnings" => Some(crate::api::command_warnings(state, active_session_id).await),
        "daemon" => Some(crate::api::command_daemon(state)),
        "rollout" => Some(crate::api::command_rollout(state, active_session_id).await),
        "feedback" => Some(crate::api::command_feedback(&cmd.args, active_session_id)),
        _ => None,
    }
}

// ── Turn-zero environment snapshot (codex ENVIRONMENT_CONTEXT port) ────────────
//
// Lifted (Rust→Rust, adapted) from:
//   codex-rs/core/src/context/world_state/environment.rs
//   codex-rs/core/src/context/world_state/environments_instructions.rs
//
// Adaptation notes (non-portable handling):
//   * codex `PathUri` cwd -> `String` native path (the host captures a
//     deterministic workspace root, not a URI).
//   * codex `NetworkContext` / `FileSystemContext` -> `Option<String>` (their
//     render is produced upstream by the host's deterministic env capture and
//     injected verbatim; codex's render methods are not re-implemented here).
//   * `from_turn_context_with_environments` / `TurnEnvironmentSnapshot` sources
//     are replaced by `turn_zero`, which reads the host's captured workspace
//     root + shell. All render / diff / snapshot logic is lifted verbatim.

pub(crate) const ENVIRONMENT_CONTEXT_OPEN_TAG: &str = "<environment_context>";
pub(crate) const ENVIRONMENT_CONTEXT_CLOSE_TAG: &str = "</environment_context>";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EnvironmentContextState {
    environments: BTreeMap<String, EnvironmentState>,
    current_date: Option<String>,
    timezone: Option<String>,
    network: Option<String>,
    filesystem: Option<String>,
    subagents: Option<String>,
}

impl EnvironmentContextState {
    /// Build the turn-zero environment snapshot from the host's deterministic
    /// capture: the active workspace root as the (single, primary) cwd, and the
    /// resolved shell from `SHELL`/`COMSPEC`.
    pub(crate) fn turn_zero(workspace: &std::path::Path, shell: Option<String>) -> Self {
        let mut environments = BTreeMap::new();
        environments.insert(
            "local".to_string(),
            EnvironmentState {
                cwd: workspace.display().to_string(),
                status: EnvironmentStatus::Available,
                shell,
                is_primary: true,
            },
        );
        Self {
            environments,
            current_date: Some(now_iso().split('T').next().unwrap_or_default().to_string()),
            timezone: None,
            network: None,
            filesystem: None,
            subagents: None,
        }
    }

    /// Rendered `<environment_context>` block to inject at session start.
    pub(crate) fn render(&self) -> String {
        format!(
            "{}{}{}",
            ENVIRONMENT_CONTEXT_OPEN_TAG,
            self.rendered_full().body(),
            ENVIRONMENT_CONTEXT_CLOSE_TAG
        )
    }

    /// Snapshot for diffing / persistence (mirrors codex `snapshot`).
    pub(crate) fn snapshot(&self) -> EnvironmentContextSnapshot {
        EnvironmentContextSnapshot {
            environments: self
                .environments
                .iter()
                .map(|(id, environment)| {
                    (
                        id.clone(),
                        EnvironmentSnapshot {
                            cwd: environment.cwd.clone(),
                            status: environment.status,
                            shell: environment.shell.clone(),
                            is_primary: self.environments.len() > 1 && environment.is_primary,
                        },
                    )
                })
                .collect(),
            current_date: self.current_date.clone(),
            timezone: self.timezone.clone(),
            network: self.network.clone(),
            filesystem: self.filesystem.clone(),
            subagents: self.subagents.clone(),
        }
    }

    /// cwd-change-refresh (mirrors codex `render_diff`): re-emit the
    /// `<environment_context>` block only when an environment cwd/status/shell,
    /// the primary flag, or a turn-context value changed, or environments were
    /// added/removed. Returns `None` when nothing changed.
    pub(crate) fn render_diff(
        &self,
        previous: Option<&EnvironmentContextSnapshot>,
    ) -> Option<String> {
        let current = self.snapshot();
        let empty = EnvironmentContextSnapshot::default();
        let previous = previous.unwrap_or(&empty);
        let turn_context_values_changed = current.current_date != previous.current_date
            || current.timezone != previous.timezone
            || current.network != previous.network
            || current.filesystem != previous.filesystem;
        let multiple_environments = self.environments.len() > 1;
        let previous_multiple_environments = previous.environments.len() > 1;
        let mut updates = self
            .environments
            .iter()
            .filter(|(id, _)| {
                let environment = &current.environments[*id];
                previous.environments.get(*id).is_none_or(|previous| {
                    multiple_environments != previous_multiple_environments
                        || !environment.has_same_diff_value(previous)
                })
            })
            .map(|(id, environment)| (id.clone(), EnvironmentUpdate::Current(environment.clone())))
            .collect::<BTreeMap<_, _>>();
        updates.extend(
            previous
                .environments
                .keys()
                .filter(|id| !self.environments.contains_key(*id))
                .map(|id| (id.clone(), EnvironmentUpdate::Unavailable)),
        );
        let legacy_single = is_legacy_single(&self.environments)
            && updates
                .values()
                .all(|update| matches!(update, EnvironmentUpdate::Current(_)));
        (!updates.is_empty() || turn_context_values_changed).then(|| {
            format!(
                "{}{}{}",
                ENVIRONMENT_CONTEXT_OPEN_TAG,
                RenderedEnvironments {
                    updates,
                    legacy_single,
                    include_primary: multiple_environments || previous_multiple_environments,
                    current_date: self.current_date.clone(),
                    timezone: self.timezone.clone(),
                    network: self.network.clone(),
                    filesystem: self.filesystem.clone(),
                    subagents: self.subagents.clone(),
                }
                .body(),
                ENVIRONMENT_CONTEXT_CLOSE_TAG
            )
        })
    }

    fn rendered_full(&self) -> RenderedEnvironments {
        RenderedEnvironments {
            updates: self
                .environments
                .iter()
                .map(|(id, environment)| {
                    (id.clone(), EnvironmentUpdate::Current(environment.clone()))
                })
                .collect(),
            legacy_single: is_legacy_single(&self.environments),
            include_primary: self.environments.len() > 1,
            current_date: self.current_date.clone(),
            timezone: self.timezone.clone(),
            network: self.network.clone(),
            filesystem: self.filesystem.clone(),
            subagents: self.subagents.clone(),
        }
    }
}

/// Persistent per-session environment state. Codex carries its world-state
/// snapshot across turns; this carrier gives the host one equivalent
/// owner for turn-zero rendering plus later diff-only refreshes.
#[derive(Default)]
pub(crate) struct SessionEnvironmentContextRuntime {
    previous: Option<EnvironmentContextSnapshot>,
}

impl SessionEnvironmentContextRuntime {
    /// Render session-start context & retain its snapshot for subsequent turns.
    pub(crate) fn turn_zero(&mut self, workspace: &std::path::Path) -> String {
        let current = EnvironmentContextState::turn_zero(workspace, resolved_shell());
        let rendered = current.render();
        self.previous = Some(current.snapshot());
        rendered
    }

    /// Refresh after a turn only when current environment state differs.
    /// Snapshot advancement is unconditional so repeated equal turns remain
    /// suppressed even when a host retains this runtime across cwd changes.
    pub(crate) fn refresh(&mut self, workspace: &std::path::Path) -> Option<String> {
        let current = EnvironmentContextState::turn_zero(workspace, resolved_shell());
        let rendered = current.render_diff(self.previous.as_ref());
        self.previous = Some(current.snapshot());
        rendered
    }
}

#[derive(Clone, Debug, PartialEq)]
struct EnvironmentState {
    cwd: String,
    status: EnvironmentStatus,
    shell: Option<String>,
    is_primary: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EnvironmentStatus {
    #[default]
    Starting,
    Available,
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
pub(crate) struct EnvironmentContextSnapshot {
    environments: BTreeMap<String, EnvironmentSnapshot>,
    current_date: Option<String>,
    timezone: Option<String>,
    network: Option<String>,
    filesystem: Option<String>,
    subagents: Option<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct EnvironmentSnapshot {
    cwd: String,
    status: EnvironmentStatus,
    shell: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_primary: bool,
}

impl EnvironmentSnapshot {
    fn has_same_diff_value(&self, other: &Self) -> bool {
        self.cwd == other.cwd
            && self.status == other.status
            && self.is_primary == other.is_primary
            && self.shell == other.shell
    }
}

enum EnvironmentUpdate {
    Current(EnvironmentState),
    Unavailable,
}

struct RenderedEnvironments {
    updates: BTreeMap<String, EnvironmentUpdate>,
    legacy_single: bool,
    include_primary: bool,
    current_date: Option<String>,
    timezone: Option<String>,
    network: Option<String>,
    filesystem: Option<String>,
    subagents: Option<String>,
}

impl RenderedEnvironments {
    fn body(&self) -> String {
        let mut rendered = "\n".to_string();
        if self.legacy_single {
            if let Some(EnvironmentUpdate::Current(environment)) = self.updates.values().next() {
                push_environment_values(&mut rendered, environment, "  ");
            }
        } else if !self.updates.is_empty() {
            rendered.push_str("  <environments>\n");
            for (id, update) in &self.updates {
                match update {
                    EnvironmentUpdate::Current(environment) => {
                        rendered.push_str("    <environment id=\"");
                        push_xml_escaped_text(&mut rendered, id);
                        rendered.push('"');
                        if self.include_primary {
                            rendered.push_str(if environment.is_primary {
                                " primary=\"true\""
                            } else {
                                " primary=\"false\""
                            });
                        }
                        rendered.push_str(">\n");
                        push_environment_values(&mut rendered, environment, "      ");
                        rendered.push_str("    </environment>\n");
                    }
                    EnvironmentUpdate::Unavailable => {
                        rendered.push_str("    <environment id=\"");
                        push_xml_escaped_text(&mut rendered, id);
                        rendered.push_str("\" status=\"unavailable\" />\n");
                    }
                }
            }
            rendered.push_str("  </environments>\n");
        }
        push_optional_element(&mut rendered, "current_date", self.current_date.as_deref());
        push_optional_element(&mut rendered, "timezone", self.timezone.as_deref());
        if let Some(network) = &self.network {
            rendered.push_str("  ");
            rendered.push_str(network);
            rendered.push('\n');
        }
        if let Some(filesystem) = &self.filesystem {
            rendered.push_str("  ");
            rendered.push_str(filesystem);
            rendered.push('\n');
        }
        if let Some(subagents) = &self.subagents {
            rendered.push_str("  <subagents>\n");
            for line in subagents.lines() {
                rendered.push_str("    ");
                rendered.push_str(line);
                rendered.push('\n');
            }
            rendered.push_str("  </subagents>\n");
        }
        rendered
    }
}

fn push_environment_values(rendered: &mut String, environment: &EnvironmentState, indent: &str) {
    rendered.push_str(indent);
    rendered.push_str("<cwd>");
    push_xml_escaped_text(rendered, &environment.cwd);
    rendered.push_str("</cwd>\n");
    if environment.status == EnvironmentStatus::Starting {
        rendered.push_str(indent);
        rendered.push_str("<status>starting</status>\n");
    }
    if let Some(shell) = &environment.shell {
        rendered.push_str(indent);
        rendered.push_str("<shell>");
        push_xml_escaped_text(rendered, shell);
        rendered.push_str("</shell>\n");
    }
}

fn push_optional_element(rendered: &mut String, name: &str, value: Option<&str>) {
    let Some(value) = value else {
        return;
    };
    rendered.push_str("  <");
    rendered.push_str(name);
    rendered.push('>');
    push_xml_escaped_text(rendered, value);
    rendered.push_str("</");
    rendered.push_str(name);
    rendered.push_str(">\n");
}

fn push_xml_escaped_text(rendered: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '&' => rendered.push_str("&amp;"),
            '<' => rendered.push_str("&lt;"),
            '>' => rendered.push_str("&gt;"),
            _ => rendered.push(ch),
        }
    }
}

fn is_legacy_single(environments: &BTreeMap<String, EnvironmentState>) -> bool {
    environments.len() == 1
        && environments
            .values()
            .all(|environment| environment.status == EnvironmentStatus::Available)
}

/// Read the host's resolved shell (SHELL on unix, COMSPEC on Windows).
pub(crate) fn resolved_shell() -> Option<String> {
    std::env::var_os("SHELL")
        .or_else(|| std::env::var_os("COMSPEC"))
        .map(|value| value.to_string_lossy().to_string())
}

#[cfg(test)]
mod snapshot_cap_tests {
    use super::cap_snapshot_block;

    #[test]
    fn multibyte_names_at_the_cap_do_not_panic() {
        let block = format!("x{}", "\u{e9}".repeat(3_000));
        assert!(!block.is_char_boundary(4096));
        let out = cap_snapshot_block(block, 4096);
        assert!(out.ends_with("</session_start_snapshot>"));
        assert!(out.contains("[session start snapshot truncated]"));
    }
}

#[cfg(test)]
mod session_posture_tests {
    use super::{
        duration_phrase, first_told_session_state, posture_block_text, sandbox_phrase,
        seed_told_session_state, session_posture_block, told_session_state_at, told_turn_key,
        ToldSessionState, TOLD_SESSION_STATE_KEY,
    };
    use rightkit_agent_policy::SandboxTier;

    #[test]
    fn the_cached_block_holds_only_what_cannot_change() {
        let block = session_posture_block("cli", 16, None);
        assert!(block.starts_with("<session_posture>") && block.ends_with("</session_posture>"));
        assert!(block.contains("a person is normally attached"));
        assert!(block.contains("at most 16 model rounds per turn"));
        // The mode and the sandbox change mid-session, so neither value is in the prefix.
        assert!(
            !block.contains("auto-safe")
                && !block.contains("strict (")
                && !block.contains("network is blocked")
        );
    }

    #[test]
    fn a_scheduled_session_says_nobody_is_attached() {
        assert!(session_posture_block("schedule", 8, None).contains("no person is attached"));
        assert!(session_posture_block("webhook", 8, None).contains("no person is attached"));
    }

    #[test]
    fn the_block_is_a_pure_function_of_its_inputs() {
        assert_eq!(
            session_posture_block("cli", 16, None),
            session_posture_block("cli", 16, None)
        );
    }

    #[test]
    fn with_limits_stated_the_posture_names_the_quarter_round_and_the_time_limit() {
        let plain = posture_block_text("schedule", 16, Some(120), false, false);
        assert_eq!(
            plain,
            posture_block_text("schedule", 16, None, false, false),
            "off: no time limit line"
        );
        assert!(!plain.contains("quarter"));
        let stated = posture_block_text("schedule", 16, Some(120), true, false);
        assert!(stated.contains(
            "a round that only runs read-only tools and writes no text counts as a quarter"
        ));
        assert!(
            stated.contains("Time limit: this run is stopped 2 min after it starts"),
            "{stated}"
        );
        assert!(!posture_block_text("cli", 16, None, true, false).contains("Time limit"));
    }

    #[test]
    fn the_short_posture_states_the_same_limits() {
        let scheduled = posture_block_text("schedule", 16, Some(120), true, true);
        for fact in [
            "No person is attached",
            "16 model rounds",
            "a quarter",
            "2 min",
            "Session state",
        ] {
            assert!(scheduled.contains(fact), "{fact}: {scheduled}");
        }
        let attended = posture_block_text("cli", 16, Some(120), false, true);
        assert!(attended.contains("waits for the person"));
        assert!(!attended.contains("2 min") && !attended.contains("quarter"));
        assert!(scheduled.len() < posture_block_text("schedule", 16, Some(120), true, false).len());
    }

    #[test]
    fn durations_read_as_a_person_says_them() {
        assert_eq!(duration_phrase(45), "45 s");
        assert_eq!(duration_phrase(300), "5 min");
        assert_eq!(duration_phrase(330), "5 min 30 s");
        assert_eq!(duration_phrase(3600), "1 h");
        assert_eq!(duration_phrase(3900), "1 h 5 min");
    }

    #[test]
    fn the_first_told_state_is_the_one_with_the_smallest_sequence() {
        let told = ToldSessionState {
            last: None,
            turns: [("seq:10", "later"), ("seq:9", "first")]
                .into_iter()
                .map(|(key, text)| (key.to_string(), text.to_string()))
                .collect(),
        };
        seed_told_session_state("s-told-first", told);
        assert_eq!(
            first_told_session_state("s-told-first").as_deref(),
            Some("first")
        );
        assert!(first_told_session_state("s-told-none").is_none());
    }

    #[test]
    fn two_turns_in_the_same_second_keep_their_own_told_state() {
        let told = ToldSessionState {
            last: Some("Session state: B".into()),
            turns: [
                (told_turn_key(3), "Session state: B".to_string()),
                (
                    "2026-12-09T11:00:00Z".to_string(),
                    "Session state: legacy".to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        };
        seed_told_session_state("s-told-same-second", told);
        assert_eq!(
            told_session_state_at("s-told-same-second", 3, "2026-12-09T11:00:00Z").as_deref(),
            Some("Session state: B")
        );
        assert_eq!(
            told_session_state_at("s-told-same-second", 7, "2026-12-09T11:00:01Z"),
            None
        );
        assert_eq!(
            told_session_state_at("s-told-same-second", 4, "2026-12-09T11:00:00Z").as_deref(),
            Some("Session state: legacy")
        );
    }

    #[test]
    fn a_resumed_session_rebuilds_each_turn_with_the_state_it_was_told() {
        let told = ToldSessionState {
            last: Some("Session state: permission mode plan; shell sandbox none.".into()),
            turns: [
                (
                    "2026-12-09T10:00:00Z".to_string(),
                    "Session state: A\n\n<session_start_git>\nx\n</session_start_git>".to_string(),
                ),
                (
                    "2026-12-09T10:05:00Z".to_string(),
                    "Session state: permission mode plan; shell sandbox none.".to_string(),
                ),
            ]
            .into_iter()
            .collect(),
        };
        let config = serde_json::json!({
            "model": "m",
            TOLD_SESSION_STATE_KEY: serde_json::to_string(&told).expect("encode"),
        })
        .to_string();
        let loaded = ToldSessionState::from_config_json(&config);
        assert_eq!(loaded.last, told.last);
        assert_eq!(loaded.turns, told.turns);
        seed_told_session_state("s-told-1", loaded);
        assert_eq!(
            told_session_state_at("s-told-1", 9, "2026-12-09T10:05:00Z").as_deref(),
            Some("Session state: permission mode plan; shell sandbox none.")
        );
        assert_eq!(
            told_session_state_at("s-told-1", 5, "2026-12-09T10:02:00Z"),
            None
        );
        let rebuilt = super::user_turn_reminder_with_state_at(
            "2026-12-09T10:00:00Z",
            &[],
            told_session_state_at("s-told-1", 1, "2026-12-09T10:00:00Z").as_deref(),
        );
        assert!(rebuilt.contains("<session_start_git>"), "{rebuilt}");
        assert!(ToldSessionState::from_config_json("{}").last.is_none());
        assert!(ToldSessionState::from_config_json("not json")
            .turns
            .is_empty());
    }

    #[test]
    fn the_sandbox_phrase_says_what_network_does() {
        assert!(sandbox_phrase(SandboxTier::Strict).contains("network is blocked"));
        assert!(sandbox_phrase(SandboxTier::WorkspaceWrite).contains("network is allowed"));
        assert!(sandbox_phrase(SandboxTier::Disabled).contains("network is allowed"));
    }
}

#[cfg(test)]
mod plain_user_text_tests {
    use super::*;

    #[test]
    fn plain_text_that_looks_like_an_array_is_not_rewritten() {
        assert_eq!(
            decorate_user_text_with_system_reminder("[1]", "r"),
            "[1]\n\nr"
        );
        assert_eq!(decorate_user_text_with_system_reminder("hi", " "), "hi");
    }

    #[test]
    fn a_message_with_an_image_keeps_its_parts() {
        let parts = r#"[{"type":"text","text":"hi"},{"type":"image_url","image_url":{"url":"u"}}]"#;
        let sent = decorate_user_payload_with_system_reminder(parts, "r");
        let sent: Vec<serde_json::Value> = serde_json::from_str(&sent).unwrap();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[1]["type"], "image_url");
        assert_eq!(sent[2]["text"], "\n\nr");
        assert_eq!(
            decorate_user_payload_with_system_reminder("[1]", "r"),
            "[1]\n\nr"
        );
    }

    #[test]
    fn a_shell_that_appears_is_an_environment_change() {
        let without = EnvironmentSnapshot {
            cwd: "/w".into(),
            status: EnvironmentStatus::Available,
            shell: None,
            is_primary: false,
        };
        let with = EnvironmentSnapshot {
            cwd: "/w".into(),
            status: EnvironmentStatus::Available,
            shell: Some("zsh".into()),
            is_primary: false,
        };
        assert!(!with.has_same_diff_value(&without));
        assert!(!without.has_same_diff_value(&with));
    }
}
