// KRN run-session composition.
//
// `run_session` is the single CLI/TUI semantic execution path. Host selection
// happens below presentation: InlineHost runs the existing runtime
// in-process, while ServiceHost adapts the existing daemon transport to the
// same session/event contract.

use super::*;

#[path = "main_runtime_session_host.rs"]
mod main_runtime_session_host;
pub(crate) use main_runtime_session_host::*;

pub(super) fn input_event_kind(event: &RunInputEvent) -> &'static str {
    match event {
        RunInputEvent::UserMessage { .. } => "user_message",
        RunInputEvent::ToolResult { .. } => "tool_result",
        RunInputEvent::Control { .. } => "control",
        RunInputEvent::ApprovalResponse { .. } => "approval_response",
    }
}

#[path = "main_runtime_run_session/hosted_run_session.rs"]
pub(super) mod hosted_run_session;

// Preserve the root names consumed by main_runtime_entry.rs. There is one
// implementation; these are visibility imports, not duplicate logic.

/// A `persistenceFailed` event ends the run (headless-cli.md section 2.5): the session's storage
/// latched, the engine stopped the turn and nothing durable follows, so no `sessionTurnFinished`
/// will ever arrive. What the turn did before the failure (a tool may have run) is not recorded,
/// so the outcome is exit 3 `unknown`, not retryable: check the workspace before running again.
pub(super) fn persistence_failed_message(event: &serde_json::Value) -> Option<String> {
    if daemon_event_kind(event) != Some("persistenceFailed") {
        return None;
    }
    let reason = event
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .unwrap_or("the event store refused a write");
    Some(format!(
        "the session could not be saved ({reason}); the turn was stopped and what it did before the failure is not recorded, so check the workspace before running it again"
    ))
}

/// Shared CLI/TUI execution entry. Host selection is deliberately beneath
/// presentation so both surfaces acquire InlineHost by default.
pub(super) async fn run_session(args: RunArgs) -> i32 {
    let code = run_session_controlled(args, RunCancellation::new()).await;
    say_abandoned_background_commands();
    code
}

/// A background command of a run without a daemon ends with this process: name each on screen.
pub(crate) fn say_abandoned_background_commands() {
    for command in rightkit_agent_engine_core::take_abandoned_background_commands() {
        eprintln!("warning: the run ended while a background command was still running; it is stopped: {command}");
    }
}

pub(super) async fn run_session_controlled(
    mut args: RunArgs,
    control: Arc<RunCancellation>,
) -> i32 {
    let _completion = RunCompletionGuard(control.clone());
    args.allowed_tools.append(&mut args.tools);
    args.disallowed_tools.append(&mut args.exclude_tools);
    // Expand pi-style include/exclude globs before both InlineHost and
    // ServiceHost see the same canonical tool filter.
    match resolve_cli_tool_filters_with_mcp(
        args.toolset.as_deref(),
        std::mem::take(&mut args.allowed_tools),
        std::mem::take(&mut args.disallowed_tools),
        args.no_mcp,
    ) {
        Ok((toolset, allowed, disallowed)) => {
            args.toolset = toolset;
            args.allowed_tools = allowed;
            args.disallowed_tools = disallowed;
        }
        Err(message) => {
            return run_error_exit(
                select_run_output_mode(&args, None),
                RunExitCode::Usage,
                &message,
            );
        }
    }
    // The route is chosen at host selection (R13); an in-process run needs
    // the local resource profile, and a daemon-routed run is not hurt by it.
    let profile =
        match rightkit_agent_coding_tools::process_resource_authority::local_resource_profile_from_env() {
            Ok(profile) => profile,
            Err(error) => {
                return run_error_exit(
                    select_run_output_mode(&args, None),
                    RunExitCode::Usage,
                    &error,
                );
            }
        };
    if let Err(existing) =
        rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile(
            profile,
        )
    {
        let message = format!(
            "InlineHost requested resource profile {profile:?}, but this process is already bound to {existing:?}"
        );
        return run_error_exit(
            select_run_output_mode(&args, None),
            RunExitCode::Usage,
            &message,
        );
    }

    let code = hosted_run_session::run_hosted(args, control).await;
    // A `SessionEnd` hook runs fire-and-forget at the end of the turn; the process exits right
    // after this, and every child dies with it (issue 448), so wait for those hooks (bounded).
    // The host can report the turn finished a moment before the engine records the session end,
    // so first wait (briefly) for that record, then for the hook tasks it started.
    rightkit_hooks::agent_hooks::wait_session_ends(std::time::Duration::from_secs(3)).await;
    rightkit_hooks::agent_hooks::wait_pending(std::time::Duration::from_secs(10)).await;
    code
}

/// What a run with no screen prints when nothing is set up: the commands to type.
pub(crate) fn nothing_set_up() -> String {
    let app = crate::host_identity::app();
    format!(
        "no model provider is configured. Do one of:\n  \
         printf %s \"$KEY\" | {app} login openrouter --with-api-key --yes   (or anthropic, google)\n  \
         {app} login openai   (ChatGPT subscription: shows an address and a code)\n  \
         {app} provider add myserver --base-url http://HOST:PORT/v1 --model MODEL --yes\n\
         then see the models with `{app} model list`, and keep one with:\n  \
         {app} config set model.default-model PROVIDER/MODEL --yes"
    )
}
