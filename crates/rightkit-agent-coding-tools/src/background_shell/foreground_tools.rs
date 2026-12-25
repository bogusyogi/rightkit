/// Record a foreground process after it has exited, timed out, or been
/// cancelled. The local runner still executes synchronously, but the process
/// table can now show durable metadata for completed foreground shell work.
pub fn record_foreground_process(
    process_id: Option<String>,
    command: String,
    output: String,
    status: BgStatus,
    store: &BgStore,
    execution_target: BgExecutionTarget,
) -> String {
    let row_id = process_id
        .as_deref()
        .map(|pid| format!("fg-{pid}"))
        .unwrap_or_else(|| format!("fg-{}", next_shell_sequence()));
    let mut bounded_output = BoundedOutput::default();
    bounded_output.push(output.as_bytes());
    let finished = !matches!(status, BgStatus::Running | BgStatus::Unknown);
    let shell = Arc::new(BgShell {
        command,
        process_kind: "foregroundShell".to_string(),
        execution_target,
        launch_proof: None,
        pid: Mutex::new(
            process_id
                .as_deref()
                .and_then(|pid| pid.parse::<u32>().ok()),
        ),
        started_at_ns: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        clock: Mutex::new(ShellClock {
            last_output_ns: (!output.is_empty()).then(now_ns),
            ended_ns: finished.then(now_ns),
        }),
        output: Mutex::new(bounded_output),
        cursor: Mutex::new(0),
        status: Mutex::new(status),
        kill_tx: Mutex::new(None),
        stdin: tokio::sync::Mutex::new(None),
        channel: Mutex::new(rightkit_sandbox::execution::ExecutionChannel::Pipe),
        control_tx: None,
        persistence: ProcessPersistence::Inline,
        lease: tokio::sync::Mutex::new(ProcessLease {
            epoch: 1,
            next_input_sequence: 0,
            last_acked_input_sequence: 0,
            attached: true,
        }),
        human: Default::default(),
        typed: Default::default(),
    });
    lock_recover(store, "background_shell.store").insert(row_id.clone(), shell);
    notify_shell_event();
    row_id
}

// ── process lifecycle inventory ─────────────────────────────────────────────

/// One typed surface for durable process inventory and control. Legacy
/// `get_shell_output`/`kill_shell` remain registered for compatibility; this
/// tool exposes the complete list/get/output/input/stop/reattach contract.
pub struct ProcessTool;

#[async_trait::async_trait]
impl Tool for ProcessTool {
    fn name(&self) -> &str {
        "process"
    }

    fn description(&self) -> &str {
        "List/get/output/input/stop/reattach daemon-owned process handles with bounded output and typed exit state."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": { "type": "string", "enum": ["list", "get", "output", "input", "resize", "eof", "stop", "attach", "detach", "ack", "reattach"] },
                "process_id": { "type": "string", "description": "Daemon process handle returned by shell" },
                "input": { "type": "string" },
                "input_base64": { "type": "string", "description": "Raw input bytes; mutually exclusive with input" },
                "size": { "type": "object", "properties": { "rows": { "type": "integer", "minimum": 1, "maximum": 32767 }, "cols": { "type": "integer", "minimum": 1, "maximum": 32767 } }, "required": ["rows", "cols"] },
                "lease_epoch": { "type": "integer", "minimum": 1 },
                "input_sequence": { "type": "integer", "minimum": 0 },
                "acknowledge_sequence": { "type": "integer", "minimum": 0 },
                "reconcile_unacknowledged_input": { "type": "string", "enum": ["delivered", "lost"] }
            }
        })
    }

    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        matches!(args["operation"].as_str(), Some("input" | "eof"))
            .then_some(rightkit_agent_policy::DurableWriteKind::ShellCommand)
    }

    fn capability_class_for(&self, args: &Value) -> Option<rightkit_agent_policy::CapabilityClass> {
        match args["operation"].as_str() {
            Some("list" | "get" | "output" | "attach" | "reattach") => {
                Some(rightkit_agent_policy::CapabilityClass::ReadFile)
            }
            _ => Some(rightkit_agent_policy::CapabilityClass::ProcessControl),
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match args["operation"].as_str() {
            Some(operation) => operation,
            None => return ToolResult::error("Missing required argument: operation"),
        };
        let Some(store) = &ctx.background_shells else {
            return ToolResult::error("Process inventory is not available in this context.");
        };
        if operation == "list" {
            let shells = lock_recover(store, "background_shell.store");
            let mut rows: Vec<Value> = shells
                .iter()
                .map(|(id, shell)| process_row(id, shell))
                .collect();
            rows.sort_by(|left, right| {
                left["processId"].as_str().cmp(&right["processId"].as_str())
            });
            return ToolResult::ok(json!({"processes": rows}).to_string());
        }
        let process_id = match args["process_id"].as_str() {
            Some(id) if !id.trim().is_empty() => id,
            _ => return ToolResult::error(format!("process {operation} requires 'process_id'.")),
        };
        let shell = lock_recover(store, "background_shell.store")
            .get(process_id)
            .cloned();
        let Some(shell) = shell else {
            return ToolResult::error(format!(
                "No daemon-owned process handle '{process_id}'; it cannot be reattached."
            ));
        };
        match operation {
            "get" => ToolResult::ok(process_row(process_id, &shell).to_string()),
            "output" => {
                let (bytes, truncated) = shell.drain_new_payload();
                let mut payload = json!({
                    "process": process_row(process_id, &shell),
                    "output": String::from_utf8_lossy(&bytes),
                    "truncated": truncated,
                });
                // The text already carries valid UTF-8 exactly; with
                // `set_background_output_base64_when_lossy` the bytes are added only when the
                // text could not (lossy), so a poll does not pay for the output twice.
                if !crate::shell::background_output_base64_when_lossy()
                    || std::str::from_utf8(&bytes).is_err()
                {
                    payload["output_base64"] = json!(rightkit_crypto::base64_encode(&bytes));
                }
                ToolResult::ok(payload.to_string())
            }
            "input" | "eof" => {
                // Rule 55: a confined agent cannot type into an unconfined shell. The operator
                // terminal launches with `sandbox_required = false` and records `enforced: false`.
                if shell.launched_unconfined() {
                    return ToolResult::error(UNCONFINED_PROCESS_INPUT_REFUSAL);
                }
                // With `set_shell_approval_for_remote_content_only` only remote (web, MCP) content
                // makes process input a durable sink that needs approval, as for the shell tool.
                let input_authorized = if crate::shell::shell_approval_for_remote_content_only() {
                    rightkit_agent_policy::shell_durable_write_is_authorized(
                        &ctx.content_provenance,
                        ctx.durable_write_approved,
                    )
                } else {
                    rightkit_agent_policy::durable_write_is_authorized(
                        &ctx.content_provenance,
                        ctx.durable_write_approved,
                    )
                };
                if !input_authorized {
                    return ToolResult::error(
                        "explicit durable-write approval required for process input/EOF",
                    );
                }
                let epoch = match args.get("lease_epoch").and_then(Value::as_u64) {
                    Some(value) => value,
                    None => return ToolResult::error("invalid_request: lease_epoch is required"),
                };
                let sequence = match args.get("input_sequence").and_then(Value::as_u64) {
                    Some(value) => value,
                    None => return ToolResult::error("invalid_request: input_sequence is required"),
                };
                if operation == "eof" {
                    return match shell.close_stdin_with_lease(epoch, sequence).await {
                        Ok(lease) => ToolResult::ok(json!({"processId": process_id, "eof": true, "leaseEpoch": lease.epoch, "nextInputSequence": lease.next_input_sequence, "lastAckedInputSequence": lease.last_acked_input_sequence}).to_string()),
                        Err(error) => ToolResult::error(error),
                    };
                }
                let bytes = match decode_process_input(&args) {
                    Ok(bytes) => bytes,
                    Err(error) => return ToolResult::error(error),
                };
                let _typing = shell.typed.gate.lock().await;
                let prior = shell.unfinished_input().await;
                if let Some(refusal) =
                    typed_input_refusal(&String::from_utf8_lossy(&bytes), &ctx.workspace_root)
                        .or_else(|| {
                            pending_input_refusal(
                                &prior,
                                &bytes,
                                shell.reads_terminal(),
                                &ctx.workspace_root,
                            )
                        })
                {
                    return ToolResult::error(refusal);
                }
                // #291: a human attached to this PTY always wins the input.
                match shell.write_agent_input_with_lease(&bytes, epoch, sequence).await {
                    Ok(AgentInputOutcome::Written(lease)) => ToolResult::ok(json!({"processId": process_id, "bytesWritten": bytes.len(), "leaseEpoch": lease.epoch, "nextInputSequence": lease.next_input_sequence, "lastAckedInputSequence": lease.last_acked_input_sequence}).to_string()),
                    Ok(AgentInputOutcome::Queued { lease, queued_bytes }) => ToolResult::ok(json!({"processId": process_id, "queued": true, "bytesQueued": bytes.len(), "queuedBytes": queued_bytes, "note": "A human is typing in this terminal, so your input was NOT sent yet. It is held and will be delivered in order once the human has been idle for 1.5 seconds. Do not resend it.", "leaseEpoch": lease.epoch, "nextInputSequence": lease.next_input_sequence, "lastAckedInputSequence": lease.last_acked_input_sequence}).to_string()),
                    Err(error) => ToolResult::error(error),
                }
            }
            "resize" => {
                let size =
                    match serde_json::from_value::<rightkit_sandbox::execution::PtySize>(
                        args["size"].clone(),
                    ) {
                        Ok(size)
                            if size.rows > 0
                                && size.cols > 0
                                && size.rows <= 32767
                                && size.cols <= 32767 =>
                        {
                            size
                        }
                        _ => return ToolResult::error(
                            "invalid_request: process resize requires size rows/cols in 1..32767",
                        ),
                    };
                match shell.resize_pty(size).await {
                    Ok(()) => ToolResult::ok(process_row(process_id, &shell).to_string()),
                    Err(error) => ToolResult::error(error),
                }
            }
            "attach" => {
                // `reconcile_unacknowledged_input`: "delivered" | "lost". Only
                // consulted when `shell.attach()` rejects because an
                // unacknowledged input range is outstanding (PTY-002: a
                // reattach must explicitly reconcile or reject unacknowledged
                // bytes rather than replaying them ambiguously). Omitting it
                // is fine for the common case where nothing is outstanding.
                let reconcile = match args.get("reconcile_unacknowledged_input").and_then(Value::as_str) {
                    Some("delivered") => Some(UnacknowledgedInputDecision::ReconcileAsDelivered),
                    Some("lost") => Some(UnacknowledgedInputDecision::ReconcileAsLost),
                    Some(other) => {
                        return ToolResult::error(format!(
                            "invalid_request: reconcile_unacknowledged_input must be 'delivered' or 'lost', got '{other}'"
                        ))
                    }
                    None => None,
                };
                let lease = match shell.attach().await {
                    Ok(lease) => lease,
                    Err(error) => match reconcile {
                        Some(decision) => shell.reattach_after_reconciling_input(decision).await,
                        None => return ToolResult::error(error),
                    },
                };
                ToolResult::ok(json!({"attached": true, "process": process_row(process_id, &shell), "leaseEpoch": lease.epoch, "nextInputSequence": lease.next_input_sequence, "lastAckedInputSequence": lease.last_acked_input_sequence, "unacknowledgedInput": lease.unacknowledged_input}).to_string())
            }
            "detach" => {
                match shell.detach().await {
                    Ok(lease) => ToolResult::ok(json!({"attached": false, "leaseEpoch": lease.epoch, "nextInputSequence": lease.next_input_sequence, "lastAckedInputSequence": lease.last_acked_input_sequence}).to_string()),
                    Err(error) => ToolResult::error(error),
                }
            }
            "ack" => {
                let epoch = match args.get("lease_epoch").and_then(Value::as_u64) { Some(value) => value, None => return ToolResult::error("invalid_request: lease_epoch is required") };
                let sequence = match args.get("acknowledge_sequence").and_then(Value::as_u64) { Some(value) => value, None => return ToolResult::error("invalid_request: acknowledge_sequence is required") };
                match shell.acknowledge_input(epoch, sequence).await {
                    Ok(lease) => ToolResult::ok(json!({"processId": process_id, "leaseEpoch": lease.epoch, "nextInputSequence": lease.next_input_sequence, "lastAckedInputSequence": lease.last_acked_input_sequence}).to_string()),
                    Err(error) => ToolResult::error(error),
                }
            }
            "stop" => {
                if shell.kill() {
                    ToolResult::ok(json!({"processId": process_id, "signal": "stop"}).to_string())
                } else {
                    ToolResult::ok(
                        json!({"processId": process_id, "signal": "none", "status": status_label(&shell.status())}).to_string(),
                    )
                }
            }
            "reattach" => {
                if matches!(shell.status(), BgStatus::Running) && shell.pid().is_none() {
                    ToolResult::error(format!(
                        "Process handle '{process_id}' lost its OS identity and cannot be safely reattached."
                    ))
                } else {
                    let reconcile = match args
                        .get("reconcile_unacknowledged_input")
                        .and_then(Value::as_str)
                    {
                        Some("delivered") => Some(UnacknowledgedInputDecision::ReconcileAsDelivered),
                        Some("lost") => Some(UnacknowledgedInputDecision::ReconcileAsLost),
                        Some(other) => return ToolResult::error(format!(
                            "invalid_request: reconcile_unacknowledged_input must be 'delivered' or 'lost', got '{other}'"
                        )),
                        None => None,
                    };
                    let lease = match shell.attach().await {
                        Ok(lease) => lease,
                        Err(error) if reconcile.is_some() && is_unacknowledged_input_error(&error) => {
                            shell.reattach_after_reconciling_input(reconcile.expect("checked above")).await
                        }
                        Err(error) => return ToolResult::error(error),
                    };
                    ToolResult::ok(json!({
                        "reattached": true,
                        "process": process_row(process_id, &shell),
                        "leaseEpoch": lease.epoch,
                        "nextInputSequence": lease.next_input_sequence,
                        "lastAckedInputSequence": lease.last_acked_input_sequence,
                        "unacknowledgedInput": lease.unacknowledged_input,
                    }).to_string())
                }
            }
            other => ToolResult::error(format!("Unknown process operation '{other}'.")),
        }
    }
}

/// Refusal text for agent `process` input or EOF aimed at a process whose launch proof says
/// `enforced: false` (rule 55).
pub(crate) const UNCONFINED_PROCESS_INPUT_REFUSAL: &str = "refused: this process was launched outside the sandbox (launch proof enforced:false, such as the operator terminal), and a sandboxed agent cannot type into an unconfined process";

fn process_row(id: &str, shell: &BgShell) -> Value {
    let target = shell.execution_target();
    // One read of the lease. While an input flush holds it nothing was read, so the lease
    // fields are `null` for this row instead of invented values.
    let lease = shell.try_lease_snapshot_now();
    json!({
        "processId": id,
        "osPid": shell.pid(),
        "kind": shell.process_kind(),
        "executionChannel": shell.execution_channel(),
        "persistence": shell.persistence().label(),
        "unconfined": shell.launched_unconfined(),
        "attached": lease.as_ref().map(|lease| lease.attached),
        "leaseEpoch": lease.as_ref().map(|lease| lease.epoch),
        "nextInputSequence": lease.as_ref().map(|lease| lease.next_input_sequence),
        "lastAckedInputSequence": lease.as_ref().map(|lease| lease.last_acked_input_sequence),
        "command": shell.command,
        "status": status_label(&shell.status()),
        "exit": shell.exit_status(),
        "startedAtNs": shell.started_at_ns().to_string(),
        "outputBytes": lock_recover(&shell.output, "background_shell.output").total_bytes(),
        "executionTarget": {
            "backendId": target.backend_id,
            "workspaceId": target.workspace_id,
            "networkProfile": target.network_profile
        }
    })
}

fn status_label(st: &BgStatus) -> String {
    match st {
        BgStatus::Running => "running".into(),
        BgStatus::Exited(c) => format!("exited (code {c})"),
        BgStatus::Killed => "killed".into(),
        BgStatus::SpawnFailed(e) => format!("spawn failed: {e}"),
        BgStatus::Unknown => "unknown (restart reconciliation required)".into(),
    }
}

// ── get_shell_output ─────────────────────────────────────────────────────────

const DEFAULT_OUTPUT_READ_BYTES: usize = 32 * 1024;
const MAX_OUTPUT_READ_BYTES: usize = 256 * 1024;
const KILL_REAP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub struct GetShellOutputTool;

#[async_trait::async_trait]
impl Tool for GetShellOutputTool {
    fn name(&self) -> &str {
        "get_shell_output"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::ReadFile)
    }

    fn description(&self) -> &str {
        "Return output from a background shell started with shell(run_in_background=true), \
         along with its run status and typed exit status. By default returns only output \
         produced since the last check; pass `since` (absolute byte offset) to re-read from an \
         offset. Output per call is bounded by `max_bytes`; `next_offset` and `more` tell you \
         how to continue."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["shell_id"],
            "properties": {
                "shell_id": { "type": "string", "description": "Id returned when the background shell was started" },
                "since": { "type": "integer", "minimum": 0, "description": "Absolute byte offset to read from; omit for new output only" },
                "max_bytes": { "type": "integer", "minimum": 1, "maximum": 262144, "description": "Maximum bytes to return (default 32768)" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let shell_id = match args["shell_id"].as_str() {
            Some(s) => s,
            None => return ToolResult::error("Missing required argument: shell_id"),
        };
        let store = match &ctx.background_shells {
            Some(s) => s,
            None => {
                return ToolResult::error("Background shells are not available in this context.")
            }
        };
        let shell = lock_recover(store, "background_shell.store")
            .get(shell_id)
            .cloned();
        match shell {
            Some(sh) => {
                let since = match args.get("since") {
                    None | Some(Value::Null) => None,
                    Some(v) => match v.as_u64() {
                        Some(n) => Some(n as usize),
                        None => {
                            return ToolResult::error(
                                "invalid_request: 'since' must be a non-negative integer",
                            )
                        }
                    },
                };
                let max_bytes = match args.get("max_bytes") {
                    None | Some(Value::Null) => DEFAULT_OUTPUT_READ_BYTES,
                    Some(v) => match v.as_u64() {
                        Some(n) if n >= 1 => (n as usize).min(MAX_OUTPUT_READ_BYTES),
                        _ => {
                            return ToolResult::error(
                                "invalid_request: 'max_bytes' must be a positive integer",
                            )
                        }
                    },
                };
                let window = sh.read_window(since, max_bytes);
                if window.beyond_end {
                    return ToolResult::error(format!(
                        "'since' offset is beyond the end of output ({} bytes so far).",
                        window.total
                    ));
                }
                let status = status_label(&sh.status());
                let exit = sh
                    .exit_status()
                    .map(|e| format!(" exit={}", serde_json::to_string(&e).unwrap_or_default()))
                    .unwrap_or_default();
                let meta = format!(
                    "offset={} next_offset={} total={} more={}",
                    window.start, window.next_offset, window.total, window.more
                );
                let text = String::from_utf8_lossy(&window.bytes);
                let body = if window.bytes.is_empty() {
                    format!("[{status}]{exit} {meta}\n(no new output)")
                } else if window.gap {
                    format!("[{status}]{exit} {meta}\n[retained output was truncated; bounded snapshot follows]\n{text}")
                } else {
                    format!("[{status}]{exit} {meta}\n{text}")
                };
                ToolResult::ok(body)
            }
            None => ToolResult::error(format!("No background shell with id '{shell_id}'.")),
        }
    }
}

// ── kill_shell ───────────────────────────────────────────────────────────────

pub struct KillShellTool;

#[async_trait::async_trait]
impl Tool for KillShellTool {
    fn name(&self) -> &str {
        "kill_shell"
    }

    fn is_read_only(&self) -> bool {
        false
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::ProcessControl)
    }

    fn description(&self) -> &str {
        "Terminate a background shell started with shell(run_in_background=true)."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["shell_id"],
            "properties": {
                "shell_id": { "type": "string" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let shell_id = match args["shell_id"].as_str() {
            Some(s) => s,
            None => return ToolResult::error("Missing required argument: shell_id"),
        };
        let store = match &ctx.background_shells {
            Some(s) => s,
            None => {
                return ToolResult::error("Background shells are not available in this context.")
            }
        };
        let shell = lock_recover(store, "background_shell.store")
            .get(shell_id)
            .cloned();
        match shell {
            Some(sh) => {
                let sent = sh.kill();
                // The runner terminates the whole process tree and waits on the
                // child before publishing a terminal status; wait for that.
                // Wait on the shared shell-event signal, not on a timer (#377): the wait costs no
                // wakeups until a shell changes state, and ends at the reap deadline otherwise.
                // Subscribe before the first status read so a change cannot be missed.
                let mut events = subscribe_shell_events();
                let deadline = tokio::time::Instant::now() + KILL_REAP_TIMEOUT;
                while matches!(sh.status(), BgStatus::Running) {
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let _ = tokio::time::timeout(deadline - now, events.changed()).await;
                }
                match sh.exit_status() {
                    Some(exit) => {
                        let verb = if sent { "Killed" } else { "Already finished:" };
                        ToolResult::ok(format!(
                            "{verb} '{shell_id}' [{}] exit={}",
                            exit.label(),
                            serde_json::to_string(&exit).unwrap_or_default()
                        ))
                    }
                    None => ToolResult::error(format!(
                        "'{shell_id}' did not finish reaping within {}s of the kill signal.",
                        KILL_REAP_TIMEOUT.as_secs()
                    )),
                }
            }
            None => ToolResult::error(format!("No background shell with id '{shell_id}'.")),
        }
    }
}

/// Why typed input is refused. A shell reads it as commands, so it gets the refusals the shell
/// tool gives the same command in any permission mode.
fn typed_input_refusal(input: &str, workspace_root: &Path) -> Option<String> {
    typed_command_refusal(input, workspace_root).or_else(|| {
        input
            .split(['\r', '\n'])
            .any(keys_rewrite_typed_text)
            .then(|| {
                "Blocked by destructive guard (line-editing keys change the typed text, so it cannot be checked): send the keys on their own, or the finished line without them.".to_string()
            })
    })
}

/// The refusal for the commands a shell may read from `input`.
fn typed_command_refusal(input: &str, workspace_root: &Path) -> Option<String> {
    let owner = rightkit_agent_policy::OwningProcess::current();
    for command in typed_readings(input) {
        if let Some(reason) = rightkit_agent_policy::catastrophic_reason(&command) {
            return Some(format!(
                "Blocked by destructive guard ({reason}): this input is refused in any mode."
            ));
        }
        if let Some(reason) = rightkit_agent_policy::owning_process_kill_reason(&command, &owner) {
            return Some(format!(
                "Permission denied: {reason} (policy: shell-command:owning-process-protection, typed into a process)"
            ));
        }
        if let Some(reason) = rightkit_agent_policy::daemon_self_protection_reason(&command, &owner)
        {
            return Some(format!(
                "Permission denied: {reason} (policy: shell-command:daemon-self-protection, typed into a process)"
            ));
        }
        if let Some(refusal) =
            crate::shell::launched_file_refusal(&command, workspace_root, workspace_root)
        {
            return Some(refusal);
        }
    }
    None
}

/// The command texts a shell may read from typed input: with control keys doing nothing, with each
/// one ending a command, and, for a shell on a pipe, with escapes as ordinary bytes.
fn typed_readings(input: &str) -> Vec<String> {
    let input = input.replace("\r\n", "\n");
    let mut readings = Vec::new();
    // Ctrl-C, and Ctrl-D on a continuation line, drop an open quote, so the text after each one is
    // also read on its own.
    let restarts = input.split(['\u{3}', '\u{4}']).skip(1);
    for part in std::iter::once(input.as_str()).chain(restarts) {
        // Arrow keys in application mode (`ESC O x`) are stripped like `ESC [ x`.
        let keys = part.replace("\u{1b}O", "\u{1b}[");
        let removed = keys
            .split(['\r', '\n'])
            .map(strip_terminal_escapes)
            .collect::<Vec<_>>()
            .join("\n");
        let broken = keys
            .split(|c: char| c.is_control() && c != '\t' && c != '\u{1b}')
            .map(strip_terminal_escapes)
            .collect::<Vec<_>>()
            .join("\n");
        let raw = part
            .split(|c: char| c.is_control() && c != '\t')
            .collect::<Vec<_>>()
            .join("\n");
        for reading in [removed, broken, raw] {
            if !readings.contains(&reading) {
                readings.push(reading);
            }
        }
    }
    readings
}

/// Whether keys in this line make the shell read other text than any of [`typed_readings`]: an
/// erase or swap key after text, or a step back with text on both sides.
fn keys_rewrite_typed_text(line: &str) -> bool {
    // Ctrl-D, Backspace, Ctrl-K, Ctrl-T, Ctrl-U, Ctrl-W, DEL, Delete, Meta-D.
    const ERASE: [&str; 9] = [
        "\u{4}",
        "\u{8}",
        "\u{b}",
        "\u{14}",
        "\u{15}",
        "\u{17}",
        "\u{7f}",
        "\u{1b}[3~",
        "\u{1b}d",
    ];
    keys_rewrite(line, &ERASE)
}

/// [`keys_rewrite_typed_text`] for a line built over several calls: the keys that
/// [`edited_text`] does not apply. Ctrl-Y puts back text killed earlier, so it counts anywhere.
fn keys_rewrite_unapplied(line: &str) -> bool {
    // Ctrl-D, Ctrl-K, Ctrl-T, Delete, Meta-D, Meta-DEL, Meta-Backspace.
    const UNAPPLIED: [&str; 7] = [
        "\u{4}",
        "\u{b}",
        "\u{14}",
        "\u{1b}[3~",
        "\u{1b}d",
        "\u{1b}\u{7f}",
        "\u{1b}\u{8}",
    ];
    line.contains('\u{19}') || keys_rewrite(line, &UNAPPLIED)
}

fn keys_rewrite(line: &str, erase: &[&str]) -> bool {
    // Ctrl-A, Ctrl-B, Left, Home, Meta-B.
    const STEP_BACK: [&str; 8] = [
        "\u{1}",
        "\u{2}",
        "\u{1b}[D",
        "\u{1b}OD",
        "\u{1b}[H",
        "\u{1b}OH",
        "\u{1b}[1~",
        "\u{1b}b",
    ];
    let has_text = |part: &str| {
        !strip_terminal_escapes(&part.replace("\u{1b}O", "\u{1b}["))
            .trim()
            .is_empty()
    };
    erase.iter().any(|key| {
        line.match_indices(*key)
            .any(|(at, _)| has_text(&line[..at]))
    }) || STEP_BACK.iter().any(|key| {
        line.match_indices(*key)
            .any(|(at, found)| has_text(&line[..at]) && has_text(&line[at + found.len()..]))
    })
}

fn decode_process_input(args: &Value) -> Result<Vec<u8>, String> {
    let bytes = match (args.get("input"), args.get("input_base64")) {
        (Some(Value::String(text)), None) if text.len() <= 65536 => text.as_bytes().to_vec(),
        (None, Some(Value::String(encoded))) if encoded.len() <= 87384 => {
            rightkit_crypto::base64_decode(encoded)
                .map_err(|_| "invalid_request: invalid base64 process input".to_string())?
        }
        _ => return Err("invalid_request: provide one bounded input or input_base64 field".into()),
    };
    if bytes.len() > 65536 {
        return Err("invalid_request: process input exceeds 65536 bytes".into());
    }
    Ok(bytes)
}
