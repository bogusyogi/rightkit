use super::*;

// ── Slash commands ────────────────────────────────────────────────────────────

pub async fn execute_daemon_command(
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
            &crate::composition::access_ctx(state),
            &cmd.args,
            active_session_id,
        )),
        "instructions" => Some(command_instructions(&cmd.args)),
        "diff" => Some(command_diff(&cmd.args).await),
        "export" => Some(
            command_export(
                &crate::composition::collaboration_ctx(state),
                &cmd.args,
                active_session_id,
            )
            .await,
        ),
        "summary" => Some(
            command_summary(
                &crate::composition::collaboration_ctx(state),
                &cmd.args,
                active_session_id,
            )
            .await,
        ),
        "handoff" | "bridge" | "ide" | "desktop" | "mobile" | "teleport" => Some(
            command_handoff(
                &crate::composition::collaboration_ctx(state),
                &cmd.args,
                active_session_id,
            )
            .await,
        ),
        "mcp" => Some(command_mcp(state, &cmd.args).await),
        "browser-consent" if crate::host_options::browser_consent_routes() => {
            Some(crate::api_browser_consent::command_browser_consent(&cmd.args).await)
        }
        "plugin" | "plugins" => Some(command_plugins(state, &cmd.args, active_session_id).await),
        "teams" => Some(render_teams_command(
            &crate::composition::collaboration_ctx(state),
        )),
        "messages" => Some(render_messages_command(
            &crate::composition::collaboration_ctx(state),
        )),
        "usage" => Some(command_usage(state, &cmd.args, active_session_id).await),
        "schedules" => Some(command_schedules(&cmd.args)),
        "skills" => Some(command_skills(state)),
        "spec" => Some(command_spec(state, &cmd.args, active_session_id).await),
        "memory" => Some(render_memory_command(&state.memory_ctx(), &cmd.args).await),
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
        "warm" => Some(crate::api::command_warm(state, &cmd.args, active_session_id).await),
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
