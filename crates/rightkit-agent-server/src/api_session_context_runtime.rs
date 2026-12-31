use super::*;
pub(crate) use rightkit_agent_server_session::reminders::*;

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

pub(crate) fn instinct_guidance_block(state: &DaemonState) -> Option<String> {
    let rules = state.active_instinct_rules();
    let rule_refs = rules.iter().map(String::as_str).collect::<Vec<_>>();
    instinct_block_from_rules(&rule_refs)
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

/// Sample the live sandbox and permission mode before building this turn's reminder.
pub(crate) fn session_state_note(
    live: &crate::api::LiveSession,
    session_id: &str,
    user_seq: i64,
) -> Option<String> {
    record_session_state(
        session_state_text(live)?,
        &live.workspace_root,
        live.storage.clone(),
        session_id,
        user_seq,
    )
}
