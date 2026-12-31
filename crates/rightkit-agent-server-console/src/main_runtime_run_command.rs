use super::worktree::{prepare_run_worktree, run_worktree_name};
use super::*;

/// Dispatch a non-interactive CLI run through the same session host as the console.
pub async fn run_command(mut args: crate::cli::CliRunArgs, yes: bool) -> ! {
    // R6/R8/R38/R40: `run`, `exec` and `-p` are `spend` with approval
    // `none`: they do the work with no flag under `auto-safe`.
    // `--dry-run` prints the receipt; `--yes` changes nothing here
    // except that `bypass` needs it; `bypass` needs trust too.
    hosted_run_session::SCHEMA_RETRIES
        .store(args.schema_retries, std::sync::atomic::Ordering::Relaxed);
    // `--oss` / `--local-provider`: route this call to a local model server.
    if args.oss || args.local_provider.is_some() {
        if let Err((code, message)) =
            apply_local_provider(args.oss, args.local_provider.as_deref(), &mut args.model).await
        {
            cli_exit(run_error_exit_on_stderr(true, code, &message));
        }
    }
    // `--search`: `web_search` ships from the first request and stays in a `--tools` list.
    if args.search {
        apply_search_flag(&mut args.tools);
    }
    let mut gate_workspace = args.workspace.clone().unwrap_or_else(default_cli_workspace);
    let gate_trust = workspace_trust_for(&gate_workspace);
    // `--auto-approve` (and the global `--yes` on a host that reads it as that flag, see
    // `cli::effective_auto_approve`) is the accept-edits mode unless a mode is named.
    let named_mode = args
        .permission_mode
        .map(|mode| mode.to_policy())
        .or_else(|| {
            crate::cli::effective_auto_approve(args.auto_approve, yes)
                .then_some(rightkit_agent_policy::PermissionMode::AcceptEdits)
        });
    let run_trust = if args.trust_workspace {
        rightkit_agent_policy::WorkspaceTrust::Trusted
    } else {
        gate_trust
    };
    if let Some(reason) = cli_gate::bypass_refusal(named_mode, yes || args.yolo, run_trust) {
        cli_exit(cli_gate::refuse_exit(
            "run",
            RunExitCode::RefusedByPolicy,
            &reason,
        ));
    }
    let requested_mode = Some(cli_gate::effective_run_mode(named_mode));
    if args.dry_run {
        cli_exit(cli_gate::dry_run_exit(
            "run",
            "spend",
            cli_gate::run_plan(&args, &gate_workspace, gate_trust),
        ));
    }
    // R8: an untrusted workspace refuses the run before any provider
    // call; `--trust-workspace` trusts it for this run only.
    if let Some(reason) = cli_gate::untrusted_workspace_refusal(gate_trust, args.trust_workspace) {
        cli_exit(cli_gate::refuse_exit(
            "run",
            RunExitCode::UntrustedWorkspace,
            &reason,
        ));
    }
    // `--continue` looks in the folder the run was started for, not in a new worktree.
    let continue_within = gate_workspace.clone();
    // `--worktree`: the run's workspace is a new git worktree of this repository,
    // made only now that the workspace is known to be trusted (and never for a dry run).
    if let Some(given) = args.worktree.clone() {
        let made = run_worktree_name(
            &given,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or(0),
        )
        .and_then(|name| prepare_run_worktree(&gate_workspace, &name));
        match made {
            Ok(path) => {
                gate_workspace = path.to_string_lossy().into_owned();
                args.workspace = Some(gate_workspace.clone());
            }
            Err(message) => cli_exit(run_error_exit_on_stderr(true, RunExitCode::Usage, &message)),
        }
    }
    if args.trust_workspace {
        let _ = RUN_TRUSTED_WORKSPACE.set(gate_workspace.clone());
        rightkit_agent_config::trust_workspace_for_this_process(&gate_workspace);
        // Content-free journal line (R19): the flag, never the path.
        tracing::info!(
            tool = "run",
            trust_workspace_for_this_run = true,
            "cli_call"
        );
    }
    // `--json` is `--output-format json`; naming the stream format too is
    // a usage error, never a silent override.
    if args.json && args.output_format == OutputFormat::StreamJson {
        cli_exit(run_error_exit_on_stderr(
                    true,
                    RunExitCode::Usage,
                    "--json prints one result value and cannot be combined with --output-format stream-json; pick one",
                ));
    }
    let mut run_session_id = args.session_id.clone();
    // R14: a request id names the session, and its message nonce makes
    // the retry replay the first admission instead of calling the
    // provider again.
    if let Some(request_id) = args.request_id.as_deref() {
        run_session_id = Some(cli_gate::request_session_id(request_id));
        let _ = RUN_REQUEST_ID.set(request_id.to_string());
    }
    if args.continue_last {
        let launch = LaunchCli {
            continue_last: true,
            workspace: args.workspace.clone(),
            provider: args.provider.clone(),
            ..LaunchCli::default()
        };
        let within = Some(continue_within.as_str());
        match interactive_session::resolve_launch_session(&launch, within).await {
            Ok(Some(session)) => run_session_id = Some(session.id),
            Ok(None) => {}
            Err(error) => cli_exit(run_error_exit_on_stderr(true, RunExitCode::Usage, &error)),
        }
    }
    if args.fork {
        let Some(source) = run_session_id.clone() else {
            cli_exit(run_error_exit_on_stderr(
                true,
                RunExitCode::Usage,
                "--fork needs --session-id or --continue",
            ));
        };
        match fork_run_session(&source, &gate_workspace).await {
            Ok(forked) => {
                hosted_run_session::RUN_FORKED_SESSION
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                run_session_id = Some(forked)
            }
            Err(error) => cli_exit(run_error_exit_on_stderr(true, RunExitCode::Generic, &error)),
        }
    }
    let actual_prompt = if matches!(args.input_format, InputFormat::StreamJson) {
        String::new()
    } else {
        let stdin_text = if args.pipe {
            crate::main_runtime::headless_input::read_stdin_bounded(
                std::io::stdin(),
                crate::main_runtime::headless_input::MAX_PIPED_STDIN_BYTES,
            )
        } else {
            Ok(None)
        };
        match stdin_text.and_then(|stdin_text| {
            crate::main_runtime::headless_input::normalize_one_shot_input(
                crate::main_runtime::headless_input::RawOneShotInput {
                    positional_prompt: args.prompt.clone(),
                    stdin_text,
                },
            )
        }) {
            Ok(input) => input.prompt,
            Err(error) => {
                let code = run_error_exit(
                    if args.stream_json
                        || args.json_event
                        || matches!(args.output_format, OutputFormat::StreamJson)
                        || matches!(args.input_format, InputFormat::StreamJson)
                    {
                        RunOutputMode::StreamJson
                    } else if args.output_schema.is_some() {
                        RunOutputMode::SchemaJson
                    } else if matches!(args.output_format, OutputFormat::Json) {
                        RunOutputMode::Json
                    } else if args.print {
                        RunOutputMode::Print
                    } else {
                        RunOutputMode::Text
                    },
                    RunExitCode::Usage,
                    &error.to_string(),
                );
                cli_exit(code);
            }
        }
    };
    let presence = if service_host_explicitly_selected() {
        crate::cli_presence::attach_cli_presence("run").await
    } else {
        None
    };
    // R15: Ctrl-C cancels the run's token; the run interrupts its turn,
    // waits for the session to settle and exits 1 `interrupted`.
    let control = RunCancellation::new();
    let on_interrupt = control.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            on_interrupt.requested.cancel();
        }
    });
    if args.verbose {
        hosted_run_session::RUN_VERBOSE.store(true, std::sync::atomic::Ordering::Relaxed);
        eprintln!(
            "[verbose] request: provider={} model={}",
            args.provider.as_deref().unwrap_or("default"),
            args.model.as_deref().unwrap_or("default")
        );
    }
    let code = run_session_controlled(
        RunArgs {
            prompt: actual_prompt,
            print: args.print,
            output_format: if args.json {
                OutputFormat::Json
            } else {
                args.output_format
            },
            json_event: args.json_event,
            model: args.model.clone(),
            provider: args.provider.clone(),
            effort: args.effort.clone(),
            workspace: args.workspace.clone(),
            permission_mode: requested_mode,
            stream_json: args.stream_json,
            exit_on_error: args.exit_on_error,
            max_turns: args.max_turns,
            allowed_tools: args
                .allowed_tools
                .iter()
                .chain(args.tools.iter())
                .cloned()
                .collect(),
            disallowed_tools: args
                .disallowed_tools
                .iter()
                .chain(args.exclude_tools.iter())
                .cloned()
                .collect(),
            toolset: args.toolset.clone(),
            own_toolset: args.own_toolset.clone(),
            trust_workspace: args.trust_workspace,
            max_budget_usd: args.max_budget_usd,
            bare: args.bare,
            safe_mode: args.safe_mode,
            system_prompt: args.system_prompt.clone(),
            system_prompt_file: args.system_prompt_file.clone(),
            append_system_prompt: args.append_system_prompt.clone(),
            append_system_prompt_file: args.append_system_prompt_file.clone(),
            mcp_config: args.mcp_config.clone(),
            session_id: run_session_id,
            add_dir: args.add_dir.clone(),
            input_format: args.input_format,
            output_schema: args.output_schema.clone(),
            image: args.image.clone(),
            ephemeral: args.ephemeral || args.no_session,
            output_last_message: args.output_last_message.clone(),
            color: args.color,
            tools: args.tools.clone(),
            exclude_tools: args.exclude_tools.clone(),
            no_mcp: args.no_mcp,
            unattended: true,
            approval_callback: args.approval_callback,
        },
        control,
    )
    .await;
    say_abandoned_background_commands();
    if let Some(presence) = presence {
        presence.detach().await;
    }
    cli_exit(code);
}
