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

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use std::path::Path;

    /// A shell with no process behind it: a write that reaches the process errors, a lease or
    /// queue change does not need one.
    fn shell_with(
        lease: ProcessLease,
        launch_proof: Option<rightkit_sandbox::execution::SandboxProcessProof>,
        persistence: ProcessPersistence,
    ) -> Arc<BgShell> {
        Arc::new(BgShell {
            command: "true".to_string(),
            process_kind: "test".to_string(),
            execution_target: BgExecutionTarget::default(),
            launch_proof,
            pid: Mutex::new(None),
            started_at_ns: 0,
            clock: Mutex::new(ShellClock::default()),
            output: Mutex::new(BoundedOutput::default()),
            cursor: Mutex::new(0),
            status: Mutex::new(BgStatus::Exited(0)),
            kill_tx: Mutex::new(None),
            stdin: tokio::sync::Mutex::new(None),
            channel: Mutex::new(rightkit_sandbox::execution::ExecutionChannel::Pipe),
            control_tx: None,
            persistence,
            lease: tokio::sync::Mutex::new(lease),
            human: Default::default(),
        })
    }

    fn lease(epoch: u64, next: u64, acked: u64, attached: bool) -> ProcessLease {
        ProcessLease {
            epoch,
            next_input_sequence: next,
            last_acked_input_sequence: acked,
            attached,
        }
    }

    fn leased_shell(lease: ProcessLease) -> Arc<BgShell> {
        shell_with(lease, None, ProcessPersistence::Service)
    }

    #[test]
    fn clean_lease_reports_no_unacknowledged_input() {
        let l = lease(1, 3, 3, false);
        assert_eq!(l.unacknowledged_input_range(), None);
        assert_eq!(l.snapshot().unacknowledged_input, None);
    }

    #[test]
    fn dirty_lease_reports_unacknowledged_range() {
        let l = lease(1, 5, 2, false);
        assert_eq!(l.unacknowledged_input_range(), Some((2, 5)));
        assert_eq!(l.snapshot().unacknowledged_input, Some((2, 5)));
    }

    #[test]
    fn unacknowledged_input_error_match_is_narrow() {
        assert!(is_unacknowledged_input_error(
            "process lease has unacknowledged input in sequence range [2, 5); reattach must explicitly reconcile or reject it via reattach_after_reconciling_input rather than resume ambiguously"
        ));
        assert!(!is_unacknowledged_input_error("stale process lease epoch"));
        assert!(!is_unacknowledged_input_error(
            "process lease has unacknowledged input in sequence range [2, 5); unrelated failure"
        ));
    }

    /// Reattaching while input is unacknowledged fails; nothing is replayed or discarded.
    #[tokio::test]
    async fn reattach_with_unacknowledged_input_is_rejected_not_replayed() {
        let shell = leased_shell(lease(1, 5, 2, false));

        assert!(shell.attach().await.is_err());

        let snap = shell.lease_snapshot().await;
        assert_eq!(snap.epoch, 1);
        assert!(!snap.attached);
        assert_eq!(snap.unacknowledged_input, Some((2, 5)));
        assert_eq!(snap.last_acked_input_sequence, 2);
        assert_eq!(snap.next_input_sequence, 5);
    }

    #[tokio::test]
    async fn bg_shell_attach_rejects_dirty_lease_and_reconciliation_clears_it() {
        let shell = leased_shell(lease(3, 5, 2, false));
        assert!(shell.attach().await.is_err());

        let reconciled = shell
            .reattach_after_reconciling_input(UnacknowledgedInputDecision::ReconcileAsDelivered)
            .await;
        assert!(reconciled.attached);
        assert_eq!(reconciled.unacknowledged_input, None);
        assert_eq!(reconciled.last_acked_input_sequence, 5);

        assert!(shell.attach().await.is_ok());
    }

    #[tokio::test]
    async fn status_change_wakes_a_subscriber_without_polling() {
        let shell = leased_shell(lease(1, 5, 2, false));
        let mut events = subscribe_shell_events();
        events.borrow_and_update();

        shell.set_status(BgStatus::Killed);

        tokio::time::timeout(std::time::Duration::from_secs(1), events.changed())
            .await
            .expect("status change must notify subscribers")
            .expect("event channel stays open");
    }

    fn proof(enforced: bool) -> rightkit_sandbox::execution::SandboxProcessProof {
        rightkit_sandbox::execution::SandboxProcessProof {
            backend: if enforced { "landlock-seccomp" } else { "none" }.into(),
            profile: "test".into(),
            enforced,
            network_enforced: enforced,
        }
    }

    fn shared_pty_shell(
        launch_proof: Option<rightkit_sandbox::execution::SandboxProcessProof>,
    ) -> Arc<BgShell> {
        shell_with(lease(1, 0, 0, true), launch_proof, ProcessPersistence::Inline)
    }

    fn ctx_with_store(root: &Path, store: BgStore) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
            .with_background_shells(store)
    }

    async fn process_tool(
        dir: &Path,
        shell: Arc<BgShell>,
        operation: &str,
    ) -> crate::tool_trait::ToolResult {
        let store: BgStore = Arc::new(Mutex::new(HashMap::new()));
        store.lock().unwrap().insert("bg-t".into(), shell);
        let ctx = ctx_with_store(dir, store);
        ProcessTool
            .execute(
                serde_json::json!({"operation": operation, "process_id": "bg-t", "input": "ls\r", "lease_epoch": 1, "input_sequence": 0}),
                &ctx,
            )
            .await
    }

    #[tokio::test]
    async fn agent_input_to_a_confined_process_is_not_refused_for_confinement() {
        let dir = tempfile::tempdir().unwrap();
        for launch_proof in [Some(proof(true)), None] {
            let shell = shared_pty_shell(launch_proof);
            assert!(!shell.launched_unconfined());
            let result = process_tool(dir.path(), shell, "input").await;
            assert!(
                !result.content.contains("outside the sandbox"),
                "{}",
                result.content
            );
        }
    }

    /// Agent input or EOF aimed at a process whose launch proof says `enforced:false` is refused
    /// with a text naming the reason, before any byte reaches the process.
    #[tokio::test]
    async fn agent_input_to_an_unconfined_process_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for operation in ["input", "eof"] {
            let shell = shared_pty_shell(Some(proof(false)));
            assert!(shell.launched_unconfined());
            let result = process_tool(dir.path(), shell.clone(), operation).await;
            assert!(result.is_error, "{operation}: {}", result.content);
            assert!(
                result.content.contains("outside the sandbox")
                    && result.content.contains("enforced:false"),
                "{operation}: {}",
                result.content
            );
            assert_eq!(shell.queued_agent_bytes(), 0);
        }
    }

    /// A held write whose lease epoch went stale before it could be flushed is reported.
    #[tokio::test]
    async fn held_write_with_a_stale_epoch_is_reported_not_dropped() {
        let shell = shared_pty_shell(None);
        shell.set_human_attached(true);
        shell.note_human_input();
        shell
            .write_agent_input_with_lease(b"stale\r", 1, 0)
            .await
            .expect("queued");
        shell.lease.lock().await.epoch = 2;
        tokio::time::sleep(HUMAN_IDLE + std::time::Duration::from_millis(400)).await;
        let failures = shell.take_input_failures();
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("stale epoch"), "{failures:?}");
    }

    /// The launch proof the real adapter reports decides whether the agent's `process` input
    /// reaches the process: an unconfined launch is refused, a confined one takes the bytes.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn real_adapter_launch_proof_gates_agent_input() {
        use crate::process_launch::LocalProcessLaunchAdapter;
        use rightkit_sandbox::execution::{
            CommandLaunchSpec, ExecutionChannel, ProcessLaunchContext,
        };
        let dir = tempfile::tempdir().unwrap();
        let store: BgStore = Arc::new(Mutex::new(HashMap::new()));
        let ctx = ctx_with_store(dir.path(), store.clone());
        for (sandbox_required, refused) in [(false, true), (true, false)] {
            if sandbox_required && !rightkit_sandbox::is_landlock_available() {
                continue;
            }
            let spec = CommandLaunchSpec {
                program: "/bin/sh".into(),
                argv: vec!["-c".into(), "cat".into()],
                cwd: dir.path().display().to_string(),
                context: ProcessLaunchContext {
                    workspace_root: dir.path().display().to_string(),
                    sandbox_profile: Some("terminalSession".into()),
                    sandbox_required,
                    network_required: false,
                },
                env: Vec::new(),
            };
            let id = spawn_managed_channel_with_kind(
                Arc::new(LocalProcessLaunchAdapter),
                spec,
                ExecutionChannel::Pipe,
                "cat".into(),
                &store,
                None,
                BgExecutionTarget::default(),
                ProcessPersistence::Inline,
                "terminalSession".into(),
            )
            .await
            .expect("launch");
            let shell = store.lock().unwrap().get(&id).cloned().unwrap();
            assert_eq!(
                shell.launched_unconfined(),
                refused,
                "required={sandbox_required}"
            );
            let lease = shell.lease_snapshot_now();
            let result = ProcessTool
                .execute(
                    serde_json::json!({
                        "operation": "input",
                        "process_id": id,
                        "input": "hello\n",
                        "lease_epoch": lease.epoch,
                        "input_sequence": lease.next_input_sequence,
                    }),
                    &ctx,
                )
                .await;
            if refused {
                assert!(result.is_error, "{}", result.content);
                assert!(
                    result.content.contains("enforced:false"),
                    "{}",
                    result.content
                );
            } else {
                assert!(!result.is_error, "{}", result.content);
                assert!(
                    result.content.contains("bytesWritten"),
                    "{}",
                    result.content
                );
            }
            let listed = ProcessTool
                .execute(
                    serde_json::json!({"operation": "get", "process_id": id}),
                    &ctx,
                )
                .await;
            assert!(
                listed
                    .content
                    .contains(&format!("\"unconfined\":{refused}")),
                "{}",
                listed.content
            );
            shell.kill();
        }
    }
}
