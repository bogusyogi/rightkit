use super::*;

impl crate::tui_host::TurnHost for EngineTurnHost {
    async fn running_work(
        &self,
        session_id: &str,
    ) -> Vec<rightkit_terminal_ui::bots_panel::RunningProjection> {
        use rightkit_terminal_ui::bots_panel::RunningProjection;
        if super::super::service_host_explicitly_selected() {
            let Ok(client) = self.daemon_client().await else {
                return Vec::new();
            };
            let processes = client.list_execution_processes().await.unwrap_or_default();
            let tasks = client
                .get_session_tasks(session_id)
                .await
                .unwrap_or_default();
            let mut rows = Vec::new();
            for process in processes.into_iter().filter(|row| {
                row.get("sessionId").and_then(serde_json::Value::as_str) == Some(session_id)
                    && row.get("status").and_then(serde_json::Value::as_str) == Some("running")
            }) {
                let id = process
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                rows.push(RunningProjection::Shell {
                    id,
                    command: process
                        .get("command")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("shell")
                        .to_string(),
                    elapsed: process
                        .get("startedAtNs")
                        .and_then(serde_json::Value::as_u64)
                        .map(|n| elapsed_since_epoch_ns(n as u128))
                        .unwrap_or_else(|| "active".into()),
                    last_output: process
                        .get("lastOutputLine")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    port: None,
                    status: process
                        .get("statusLabel")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("running")
                        .to_string(),
                });
            }
            for task in tasks.into_iter().filter(|task| {
                task.get("state").and_then(serde_json::Value::as_str) == Some("inProgress")
            }) {
                rows.push(RunningProjection::Task {
                    id: task
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    name: task
                        .get("title")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("task")
                        .to_string(),
                    step: task
                        .get("category")
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| !value.is_empty())
                        .unwrap_or("in progress")
                        .to_string(),
                    elapsed: task
                        .get("updatedAt")
                        .and_then(serde_json::Value::as_str)
                        .map(elapsed_since_created)
                        .unwrap_or_else(|| "active".into()),
                    status: "running".into(),
                });
            }
            return rows;
        }
        let Some(super::super::SessionExecutionHost::Inline(host)) =
            super::super::SessionExecutionHost::select_if_ready()
        else {
            return Vec::new();
        };
        let Some(live) = host.state.get_session(session_id) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        let shells = live
            .background_shells
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for (id, shell) in shells.iter() {
            if !matches!(
                shell.status(),
                rightkit_agent_coding_tools::background_shell::BgStatus::Running
            ) {
                continue;
            }
            let output = shell.output_snapshot();
            let last_output = output
                .lines()
                .rev()
                .find(|line| !line.trim().is_empty())
                .unwrap_or_default()
                .chars()
                .rev()
                .take(100)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            // Background shell metadata does not currently expose an
            // observed listening socket; do not infer ports from command text.
            let port = None;
            let elapsed = elapsed_since_epoch_ns(shell.started_at_ns());
            let status = match shell.status() {
                rightkit_agent_coding_tools::background_shell::BgStatus::Running => {
                    "running".to_string()
                }
                rightkit_agent_coding_tools::background_shell::BgStatus::Exited(code) => {
                    format!("exited {code}")
                }
                rightkit_agent_coding_tools::background_shell::BgStatus::Killed => {
                    "stopped".to_string()
                }
                rightkit_agent_coding_tools::background_shell::BgStatus::SpawnFailed(error) => {
                    format!("failed: {error}")
                }
                rightkit_agent_coding_tools::background_shell::BgStatus::Unknown => {
                    "unknown".to_string()
                }
            };
            rows.push(RunningProjection::Shell {
                id: id.clone(),
                command: shell.command.clone(),
                elapsed,
                last_output,
                port,
                status,
            });
        }
        drop(shells);
        let tasks = live.tasks.lock().unwrap_or_else(|e| e.into_inner());
        for task in tasks
            .iter()
            .filter(|task| task.state == rightkit_agent_engine_protocol::TaskState::InProgress)
        {
            rows.push(RunningProjection::Task {
                id: task.id.clone(),
                name: task.title.clone(),
                step: if task.category.is_empty() {
                    "in progress".into()
                } else {
                    task.category.clone()
                },
                elapsed: elapsed_since_created(&task.updated_at),
                status: "running".into(),
            });
        }
        rows
    }

    async fn stop_running_work(
        &self,
        session_id: &str,
        kind: &str,
        id: &str,
    ) -> Result<String, String> {
        if super::super::service_host_explicitly_selected() {
            let client = self.daemon_client().await?;
            return match kind {
                "shell" => {
                    client.stop_execution_process(id).await?;
                    Ok(format!("Stopped shell {id}."))
                }
                "task" => {
                    client.cancel_session_task(session_id, id).await?;
                    Ok(format!("Cancelled task {id}."))
                }
                other => Err(format!("Unsupported running work kind: {other}")),
            };
        }
        let Some(super::super::SessionExecutionHost::Inline(host)) =
            super::super::SessionExecutionHost::select_if_ready()
        else {
            return Err("Live process control is unavailable for this host".into());
        };
        let sessions = host
            .state
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(live) = sessions.get(session_id) else {
            return Err(format!("Session {session_id} is not live"));
        };
        if kind == "task" {
            let mut tasks = live.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let cancelled =
                rightkit_agent_orchestration::coding::task_list_projection::mark_cancelled(
                    &mut tasks,
                    id,
                    format!(
                        "unix:{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs())
                    ),
                )
                .map_err(|error| error.to_string())?;
            let task_snapshot = tasks.clone();
            drop(tasks);
            let seq = live.conduit.next_seq();
            live.conduit.publish(
                rightkit_agent_engine_protocol::ProtocolEvent::TaskGraphUpdated {
                    session_id: session_id.to_string(),
                    seq,
                    created_at: format!(
                        "unix:{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs())
                    ),
                    summary: format!("Task {} cancelled by user from TUI", cancelled.id),
                    tasks: task_snapshot,
                },
            );
            let seq = live.conduit.next_seq();
            live.conduit.publish(
                rightkit_agent_engine_protocol::ProtocolEvent::UserMessageSubmitted {
                    session_id: session_id.to_string(),
                    seq,
                    created_at: format!(
                        "unix:{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs())
                    ),
                    text: format!(
                        "Cancelled task {} from the TUI Running panel.",
                        cancelled.id
                    ),
                    nonce: None,
                    trust: None,
                    attachments: Vec::new(),
                },
            );
            return Ok(format!("Cancelled task {}.", cancelled.id));
        }
        if kind != "shell" {
            return Err(format!("Unsupported running work kind: {kind}"));
        }
        {
            let shells = live
                .background_shells
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(shell) = shells.get(id) {
                let killed = shell.kill();
                if killed {
                    let seq = live.conduit.next_seq();
                    live.conduit.publish(
                        rightkit_agent_engine_protocol::ProtocolEvent::UserMessageSubmitted {
                            session_id: session_id.to_string(),
                            seq,
                            created_at: format!(
                                "unix:{}",
                                std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map_or(0, |d| d.as_secs())
                            ),
                            text: format!(
                                "Stopped background shell {id} from the TUI Running panel."
                            ),
                            nonce: None,
                            trust: None,
                            attachments: Vec::new(),
                        },
                    );
                }
                return Ok(if killed {
                    format!("Stopped shell {id}.")
                } else {
                    format!("Shell {id} was already stopping.")
                });
            }
        }
        Err(format!("No live shell {id} is attached to this host"))
    }

    async fn running_output(&self, id: &str) -> Result<String, String> {
        if super::super::service_host_explicitly_selected() {
            return self.daemon_client().await?.execution_process_logs(id).await;
        }
        let Some(super::super::SessionExecutionHost::Inline(host)) =
            super::super::SessionExecutionHost::select_if_ready()
        else {
            return Err("Live shell output is unavailable for this host".into());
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
                return Ok(shell.output_snapshot());
            }
        }
        Err(format!("No live shell {id} is attached to this host"))
    }

    async fn pty_attach(
        &self,
        id: &str,
    ) -> Result<rightkit_terminal_ui::pty_attach::PtyLease, String> {
        if super::super::service_host_explicitly_selected() {
            let (epoch, next_sequence) = self
                .daemon_client()
                .await?
                .attach_execution_process(id)
                .await?;
            return Ok(rightkit_terminal_ui::pty_attach::PtyLease {
                epoch,
                next_sequence,
            });
        }
        let shell = self.live_pty_shell(id)?;
        let lease = shell.attach().await?;
        // #291: a human is now attached; the agent's input yields to them.
        shell.set_human_attached(true);
        Ok(rightkit_terminal_ui::pty_attach::PtyLease {
            epoch: lease.epoch,
            next_sequence: lease.next_input_sequence,
        })
    }

    async fn pty_write(
        &self,
        id: &str,
        bytes: &[u8],
        epoch: u64,
        sequence: u64,
    ) -> Result<(), String> {
        if super::super::service_host_explicitly_selected() {
            let text =
                std::str::from_utf8(bytes).map_err(|_| "PTY input must be UTF-8".to_string())?;
            return self
                .daemon_client()
                .await?
                .write_execution_process_stdin(id, text, epoch, sequence)
                .await;
        }
        let shell = self.live_pty_shell(id)?;
        // #291: any human input releases the agent's lease.
        shell.note_human_input();
        shell
            .write_stdin_bytes_with_lease(bytes, epoch, sequence)
            .await
            .map(|_| ())
    }

    async fn pty_resize(&self, id: &str, rows: u16, cols: u16) -> Result<(), String> {
        if super::super::service_host_explicitly_selected() {
            return self
                .daemon_client()
                .await?
                .resize_execution_process(id, rows, cols)
                .await;
        }
        self.live_pty_shell(id)?
            .resize_pty(rightkit_sandbox::execution::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .await
    }

    async fn pty_detach(&self, id: &str) -> Result<(), String> {
        if super::super::service_host_explicitly_selected() {
            return self
                .daemon_client()
                .await?
                .detach_execution_process(id)
                .await;
        }
        // Inline processes cannot be detached (the engine refuses); the
        // lease simply stays with this host, so there is nothing to release.
        let shell = self.live_pty_shell(id)?;
        shell.set_human_attached(false);
        let _ = shell.detach().await;
        Ok(())
    }

    fn plain_output(&self) -> bool {
        self.plain_output
    }

    fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    fn permission_mode(&self) -> rightkit_agent_policy::PermissionMode {
        self.current_permission_mode()
    }

    fn permission_warning(&self) -> Option<&'static str> {
        let pending = self
            .pending_route
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|(_, provider, _)| provider.clone());
        let provider = pending.unwrap_or_else(|| self.committed_provider_id());
        (provider == "antigravity"
            && self.current_permission_mode() != rightkit_agent_policy::PermissionMode::Bypass)
            .then_some("Antigravity uses its own permission rules")
    }

    fn set_permission_mode(&self, mode: rightkit_agent_policy::PermissionMode) {
        self.store_permission_mode(mode);
    }

    fn spawn_turn(&self, prompt: String) -> tokio::task::JoinHandle<i32> {
        self.spawn_turn_inner(prompt)
    }

    fn readiness(&self) -> Option<tokio::sync::watch::Receiver<crate::tui_host::HostReadiness>> {
        Some(self.readiness_tx.subscribe())
    }

    async fn cancel_turn(&self) -> Result<(), String> {
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let agent = self
            .agent_turn
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        // Both are stopped whatever the other answers.
        let (agent, chat) = tokio::join!(
            async {
                let Some(agent) = agent else {
                    return Ok(());
                };
                let stopped = agent.cancel_and_wait().await;
                // Kept until it settles, so that a press that gave up waiting can ask again.
                if agent.completion.borrow().is_some() {
                    self.agent_turn
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take();
                }
                stopped
            },
            async {
                match control {
                    Some(control) => control.cancel_and_wait().await,
                    None => Ok(()),
                }
            },
        );
        agent.and(chat)
    }

    async fn resolve_approval(
        &self,
        approval_session: &str,
        tool_call_id: &str,
        decision: rightkit_agent_engine_protocol::ReviewDecision,
    ) -> Result<(), String> {
        // A card raised for an inline `!{cmd}` of a typed prompt: the expansion is waiting on it.
        if let Some(waiting) = take_inline_shell_approval(tool_call_id) {
            let _ = waiting.send(decision);
            return Ok(());
        }
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let control = control.ok_or("No active turn owns this approval")?;
        let (host, session_id) = control.host.get().ok_or("Turn host is not ready")?;
        let approval_session = if approval_session == "local" {
            session_id.as_str()
        } else {
            approval_session
        };
        if session_id != approval_session {
            return Err("Approval belongs to a different session".into());
        }
        host.resolve_approval_decision(session_id, tool_call_id, decision)
            .await
    }

    async fn resolve_credential_request(
        &self,
        session_id: &str,
        request_id: &str,
        action: &str,
        secret: Option<&str>,
    ) -> Result<(), String> {
        // The TUI names the view's session "local" until the turn binds a
        // real one; resolve it to the active turn's session like approvals.
        let session_id = self.resolve_turn_session(session_id);
        let host = super::super::SessionExecutionHost::select().await?;
        host.resolve_credential_request(&session_id, request_id, action, secret)
            .await
    }

    async fn permission_rules(
        &self,
        session_id: &str,
    ) -> Result<Vec<crate::tui_host::PermissionRuleView>, String> {
        let session_id = self.resolve_turn_session(session_id);
        let host = super::super::SessionExecutionHost::select().await?;
        Ok(host
            .permission_rules(&session_id)
            .await?
            .into_iter()
            .map(|(pattern, effect)| crate::tui_host::PermissionRuleView { pattern, effect })
            .collect())
    }

    async fn install_permission_rule(
        &self,
        session_id: &str,
        pattern: &str,
        workspace_root: &str,
    ) -> Result<(), String> {
        let session_id = self.resolve_turn_session(session_id);
        let host = super::super::SessionExecutionHost::select().await?;
        host.install_permission_rule(&session_id, pattern, workspace_root)
            .await
    }

    async fn resolve_mcp_elicitation(
        &self,
        session_id: &str,
        request_id: &str,
        action: rightkit_agent_engine_protocol::ElicitationAction,
        content: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let session_id = self.resolve_turn_session(session_id);
        let host = super::super::SessionExecutionHost::select().await?;
        host.resolve_mcp_elicitation(&session_id, request_id, action, content)
            .await
    }

    async fn steer_turn(&self, text: &str) -> Result<(), String> {
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or("No active turn to steer")?;
        let (host, session_id) = control.host.get().ok_or("Turn host is not ready")?;
        // The turn goes on after a chat switch; what is typed in another chat is not for it.
        if *session_id != self.current_session_id() {
            return Err("The running turn belongs to another chat".to_string());
        }
        host.steer(session_id, text).await
    }

    async fn answer_question(
        &self,
        question_id: &str,
        answers: serde_json::Value,
    ) -> Result<(), String> {
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or("No active turn owns this question")?;
        let (host, session_id) = control.host.get().ok_or("Turn host is not ready")?;
        host.answer_question(session_id, question_id, answers).await
    }

    async fn decline_open_interactions_as_detached(
        &self,
        approval_ids: Vec<(String, String)>,
        question_ids: Vec<String>,
        plan_ids: Vec<String>,
    ) {
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let Some((host, session_id)) = control.as_ref().and_then(|control| control.host.get())
        else {
            return;
        };
        // A resolve error means the engine already closed the card.
        for (_, call_id) in approval_ids {
            let _ = host
                .resolve_approval_body(
                    session_id,
                    serde_json::json!({
                        "toolCallId": call_id, "approved": false, "reason": "detached",
                    }),
                )
                .await;
        }
        for question_id in question_ids {
            let _ = host
                .answer_question(
                    session_id,
                    &question_id,
                    serde_json::json!({"declined": true, "reason": "detached"}),
                )
                .await;
        }
        for plan_id in plan_ids {
            let _ = host.resolve_plan(session_id, &plan_id, false).await;
        }
    }

    async fn resolve_plan(&self, plan_id: &str, approved: bool) -> Result<(), String> {
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or("No active turn owns this plan")?;
        let (host, session_id) = control.host.get().ok_or("Turn host is not ready")?;
        host.resolve_plan(session_id, plan_id, approved).await
    }

    async fn resolve_plan_with_context(
        &self,
        plan_id: &str,
        approved: bool,
        clear_context: bool,
    ) -> Result<(), String> {
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or("No active turn owns this plan")?;
        let (host, session_id) = control.host.get().ok_or("Turn host is not ready")?;
        host.resolve_plan_with_context(session_id, plan_id, approved, clear_context)
            .await
    }

    fn resolve_command(&self, input: &str) -> Option<String> {
        if matches!(input.trim(), "/login" | "login" | "/logout" | "logout") {
            return Some(input.trim().trim_start_matches('/').to_string());
        }
        // Routed through the trait, not `CommandRouter`'s inherent
        // method, so `component::CommandSource` -- the seam
        // `CommandRouter` implements at `command_registry.rs:677` -- has
        // a real, non-test caller: this is exactly the "slash command
        // and its CLI subcommand are one implementation" contract the
        // trait exists to enforce.
        crate::cli::command_registry::CommandRouter.resolve(input)
    }

    fn custom_command_prompt(&self, input: &str) -> Option<String> {
        let trimmed = input.trim_start();
        if !trimmed.starts_with('/') {
            return None;
        }
        let head = trimmed.split_whitespace().next()?;
        // Issue 440: a built-in whose work is a model turn (`/commit`) returns
        // `submit_message` from the shared command table, the same result the
        // daemon gives desktop and web. Submitting it here sends it down the
        // typed-input path, so the turn owns the human event stream and its
        // `git commit` approval reaches the user. While a turn or approval is
        // unsettled it is left to the normal slash path, which refuses
        // commands that are not valid mid-turn.
        let busy = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|control| control.require_settled().is_err())
            .unwrap_or(false);
        if !busy {
            use rightkit_agent_skills::CommandAction;
            let result = rightkit_agent_skills::SlashCommand::parse(trimmed).and_then(|command| {
                rightkit_agent_skills::CommandRegistry::new().execute(&command.name, &command.args)
            });
            if let Some(result) = result.filter(|result| result.success) {
                if let CommandAction::SubmitMessage(prompt) = result.action {
                    if !prompt.trim().is_empty() {
                        self.enqueue_text(&result.output);
                        return Some(prompt);
                    }
                }
            }
        }
        // A built-in (or login/logout) always wins over a custom file.
        if crate::tui_host::TurnHost::resolve_command(self, head).is_some() {
            return None;
        }
        let workspace = std::path::PathBuf::from(self.active_workspace_root()?);
        crate::custom_commands::set_active_workspace(&workspace);
        let commands = crate::custom_commands::cached_commands();
        let rest = trimmed[head.len()..].trim();
        let trust = crate::main_runtime::workspace_trust_for(&workspace.to_string_lossy());
        let expanded = crate::custom_commands::expand_by_name(
            &commands,
            head,
            rest,
            self.current_permission_mode(),
            trust,
            &workspace,
        )?;
        let prompt = expanded.prompt.clone();
        for warning in &expanded.warnings {
            self.enqueue_text(warning);
        }
        *self
            .pending_command_turn
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = (!expanded.is_empty()).then_some(expanded);
        Some(prompt)
    }

    fn check_command(&self, name: &str, mid_turn: bool) -> Result<(), String> {
        if !mid_turn || matches!(name, "login" | "logout") {
            return Ok(());
        }
        crate::cli::command_registry::enforce_mid_turn(name)
    }

    async fn execute_command(&self, name: &str, rest: &str) -> bool {
        // `/models` printed where to find the model list instead of showing it.
        let name = if name == "/models" { "/model" } else { name };
        let stop = self.execute_command_inner(name, rest).await;
        // The footer's `warm` mark otherwise waits for the next turn's nav refresh.
        if name == "/warm" {
            if let Some(host) = super::super::SessionExecutionHost::select_if_ready() {
                if let Ok(Some(row)) = host.session_snapshot(&self.current_session_id()).await {
                    let on = row["keepWarm"].as_bool().unwrap_or(false);
                    self.keeps_warm
                        .store(on, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        stop
    }

    async fn plugin_ui_slots(&self) -> Vec<crate::tui_plugin_slots::SlotSpec> {
        match engine_host_slash_output(self, "/plugins ui").await {
            Some(text) => crate::tui_plugin_slots::parse_slot_list(&text),
            None => Vec::new(),
        }
    }

    async fn plugin_slot_output(&self, slot_id: &str) -> Option<String> {
        if slot_id.is_empty()
            || !slot_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        {
            return None;
        }
        // Before the first turn the session is not stored yet, so the
        // daemon has no workspace for it: send the folder its turns will run in.
        let workspace = self.active_workspace_root();
        engine_host_slash_output_in(
            self,
            &format!("/plugins ui {slot_id}"),
            workspace.as_deref(),
        )
        .await
    }

    fn attach_input_pause(&self, pause: std::sync::Arc<crate::tui_host::InputPause>) {
        // Store the drive-loop's handshake so `/onboard` can take the
        // exclusive tty (reader-acknowledged) while its prompts run.
        let mut shared = self
            .input_pause_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *shared = Some(pause);
    }

    fn input_paused(&self) -> bool {
        self.input_pause_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|pause| pause.is_paused())
    }

    fn take_input_drain(&self) -> bool {
        // One-shot: the drive loop reads this exactly once per pause and
        // discards the stale queued events. `pause_input` sets it; the
        // drive loop clears it by reading it.
        self.input_drain_pending
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    async fn refresh_nav(
        &self,
        nav: &mut rightkit_terminal_ui::nav::NavView,
        turn_in_flight: bool,
    ) {
        self.refresh_nav_inner(nav, turn_in_flight).await
    }

    async fn stop_remote_subtree(
        &self,
        scope: &[rightkit_terminal_ui::nav::AgentId],
    ) -> Result<usize, String> {
        // Each id in the subtree scope is itself a daemon session (a roster
        // sub_session_id or the root session id); the daemon's /interrupt
        // recursively cancels a sub-session's descendants, so interrupting
        // every id in the scope stops exactly that subtree. A failure on
        // one id is reported; the rest are still attempted. Both host
        // kinds go through `SessionExecutionHost::interrupt` — InlineHost
        // interrupts in-process (the daemon client is never available
        // here), ServiceHost through the existing client transport.
        let host = super::super::SessionExecutionHost::select().await?;
        let mut stopped = 0usize;
        let mut first_error: Option<String> = None;
        for id in scope {
            match host.interrupt(&id.0).await {
                Ok(()) => stopped += 1,
                Err(e) if first_error.is_none() => first_error = Some(e),
                Err(_) => {}
            }
        }
        if let Some(error) = first_error {
            Err(format!("stopped {stopped} agent(s); {error}"))
        } else {
            Ok(stopped)
        }
    }

    async fn message_remote_agent(
        &self,
        agent: &rightkit_terminal_ui::nav::AgentId,
        text: &str,
    ) -> Result<(), String> {
        let host = super::super::SessionExecutionHost::select().await?;
        host.steer(&agent.0, text).await
    }

    async fn new_session(&self) -> Result<rightkit_terminal_ui::nav::SessionId, String> {
        // A brand-new durable root session in the folder of the chat in view (the selected
        // repository, its recorded folder, else the launch workspace); the old session keeps
        // running.
        let root = match self.active_workspace_root() {
            Some(root) => root,
            None => std::env::current_dir()
                .map_err(|e| format!("workspace root unavailable: {e}"))?
                .to_string_lossy()
                .to_string(),
        };
        let id = match resolve_repository_selection(&root) {
            Ok(scope) => self.start_session_in_scope(scope).await?.1,
            // D18: no enrollable repository (context unavailable) — start
            // an unscoped session in a real project folder, never refuse.
            Err(_) if is_workspace_candidate(std::path::Path::new(&root)) => {
                self.start_session_at_root(root.clone(), None).await?
            }
            Err(error) => return Err(error),
        };
        // A preset applied since the last new chat gives this chat its tools and prompt.
        bind_pending_preset_parts(&id);
        self.timeline_cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        Ok(rightkit_terminal_ui::nav::SessionId(id))
    }

    async fn switch_session(
        &self,
        id: &rightkit_terminal_ui::nav::SessionId,
    ) -> Result<(), String> {
        self.switch_session_inner(id).await
    }

    async fn fetch_agent_transcript(
        &self,
        id: &rightkit_terminal_ui::nav::AgentId,
    ) -> Option<String> {
        // Read-only view of a sub-agent: pull its bounded scrollback and
        // render the recent user/assistant/tool events as an excerpt, and
        // SEED the per-agent cursor the maintenance tick polls from. The
        // cursor is advanced past the FULL event set before bounding, so
        // events older than the newest window are deliberately skipped
        // once — never replayed by later polls. Events come through
        // `SessionExecutionHost::events_after`: InlineHost reads its
        // composed state's durable store (the daemon client is never
        // available here); ServiceHost uses the same client transport.
        let host = super::super::SessionExecutionHost::select().await.ok()?;
        let events = host.events_after(&id.0, 0).await.ok()?;
        let cursor = advance_agent_cursor(0, &events);
        if let Ok(mut cursors) = self.viewed_cursors.lock() {
            cursors.insert(id.0.clone(), cursor);
        }
        let window = newest_agent_events(&events, AGENT_TRANSCRIPT_WINDOW);
        let lines: Vec<String> = window
            .iter()
            .filter_map(|event| agent_event_display_line(event))
            .collect();
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }

    async fn poll_agent_transcript(
        &self,
        id: &rightkit_terminal_ui::nav::AgentId,
    ) -> Option<Vec<String>> {
        // P1-5 live agent transcript: fetch ONLY events newer than this
        // agent's last-seen cursor (bounded increments, never a full
        // replay from 0), advance the cursor, and hand back the bounded
        // newest window of new display lines. Reading history never
        // pauses or owns the viewed worker. Same `SessionExecutionHost`
        // event seam as `fetch_agent_transcript` — never `daemon_client`,
        // which is unavailable under InlineHost.
        let host = super::super::SessionExecutionHost::select().await.ok()?;
        let cursor = self
            .viewed_cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id.0)
            .copied()
            .unwrap_or(0);
        let events = host.events_after(&id.0, cursor).await.ok()?;
        let fresh = fresh_agent_events(&events, cursor);
        if fresh.is_empty() {
            return None;
        }
        let next = advance_agent_cursor(cursor, &fresh);
        if let Ok(mut cursors) = self.viewed_cursors.lock() {
            cursors.insert(id.0.clone(), next);
        }
        let window = newest_agent_events(&fresh, AGENT_TRANSCRIPT_WINDOW);
        let lines: Vec<String> = window
            .iter()
            .filter_map(|event| agent_event_display_line(event))
            .collect();
        if lines.is_empty() {
            None
        } else {
            Some(lines)
        }
    }

    async fn poll_timeline_events(
        &self,
    ) -> Vec<rightkit_terminal_ui::transcript::timeline::DaemonEvent> {
        // Renderer-owned command output (help/model/repo/effort/status
        // and slash results) drains first so it is ordered before any
        // daemon events admitted since the last poll.
        let queued: Vec<rightkit_terminal_ui::transcript::timeline::DaemonEvent> = self
            .host_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        let active_session = self
            .active_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let session_id = if active_session.is_empty() {
            self.session_id.clone()
        } else {
            active_session
        };
        let cursor = self
            .timeline_cursors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&session_id)
            .copied()
            .unwrap_or(0);
        let control = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let bound = control
            .as_ref()
            .and_then(|control| control.host.get())
            .filter(|(_, bound_session)| bound_session == &session_id);
        let result = if let Some((host, _)) = bound {
            Some(host.events_after(&session_id, cursor).await)
        } else if crate::main_runtime::service_host_explicitly_selected() {
            // Preserve ServiceHost history/navigation before a local turn
            // binds. Inline mode refuses daemon discovery in this helper.
            let backing_off = self
                .timeline_poll_backoff
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .blocked();
            if backing_off {
                None
            } else {
                match self.daemon_client().await {
                    Ok(client) => {
                        let events = client.events_after(&session_id, cursor).await;
                        let mut backoff = self
                            .timeline_poll_backoff
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if events.is_err() {
                            backoff.note_failure();
                        } else {
                            backoff.note_success();
                        }
                        Some(events)
                    }
                    Err(_) => {
                        self.timeline_poll_backoff
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .note_failure();
                        None
                    }
                }
            }
        } else {
            // InlineHost reads its composed state's durable store through
            // the shared host surface — never daemon discovery.
            // It never builds: a slow or failing context build must not
            // stall the terminal loop, and there is nothing to read
            // until the state exists.
            match super::super::SessionExecutionHost::select_if_ready() {
                Some(host) => Some(host.events_after(&session_id, cursor).await),
                None => None,
            }
        };
        let durable = match result {
            Some(Ok(events)) => fresh_agent_events(&events, cursor),
            _ => Vec::new(),
        };
        let next = advance_agent_cursor(cursor, &durable);
        if next > cursor {
            if let Ok(mut cursors) = self.timeline_cursors.lock() {
                cursors.insert(session_id.clone(), next);
            }
        }
        // Live projections (token/tool-output deltas) are not in the
        // durable journal; they arrive on the turn's live stream.
        let merged = {
            let mut pending = self.live_pending.lock().unwrap_or_else(|e| e.into_inner());
            // Another chat's turn keeps its deltas until that chat is viewed again.
            if let Some(control) = control.as_ref().filter(|_| bound.is_some()) {
                let now = std::time::Instant::now();
                pending.extend(
                    control
                        .drain_live_projections()
                        .into_iter()
                        .map(|e| (now, e)),
                );
            }
            let ready = ready_projections(&mut pending, &session_id, next);
            merge_live_projections(durable.clone(), ready)
        };
        if merged.is_empty() {
            return queued;
        }
        let can_respond = bound.is_some()
            && control
                .as_ref()
                .is_some_and(|control| control.completion.borrow().is_none());
        let mut events: Vec<_> = queued;
        events.extend(reasoning_before_answer(
            merged
                .iter()
                .filter_map(daemon_event_to_timeline_event)
                .map(|event| project_owned_interaction(event, can_respond))
                .collect(),
        ));
        events
    }

    /// Producers that can emit while no local turn runs: queued
    /// renderer-owned command output ALWAYS drains (it exists precisely
    /// when nothing else produces), an InlineHost has a live durable
    /// event source through its composed state, and a resolved
    /// ServiceHost feed can emit. Reading the already-populated slot —
    /// never calling `daemon_client()` — keeps an idle tick from
    /// autostarting a daemon purely to watch it.
    fn external_feed_available(&self) -> bool {
        if self
            .host_events
            .lock()
            .map(|queue| !queue.is_empty())
            .unwrap_or(false)
        {
            return true;
        }
        if !crate::main_runtime::service_host_explicitly_selected() {
            // InlineHost: `poll_timeline_events` reads the shared
            // in-process event store — live events are always possible.
            return true;
        }
        self.daemon
            .lock()
            .map(|slot| slot.is_some())
            .unwrap_or(false)
    }

    fn take_resume_floor(&self) -> Option<(i64, bool)> {
        self.resume_floor
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    async fn fetch_older_history_page(
        &self,
        before_seq: i64,
        limit: usize,
    ) -> Result<Vec<crate::tui_host::HistoryPageEntry>, String> {
        // P2-5: page older durable history for the ACTIVE session. Both
        // transports go through `SessionExecutionHost::fetch_history`
        // (exclusive `before_seq` cursor, ascending page order, finite
        // limit, missing-session and corrupt-history errors): InlineHost
        // serves its composed state's durable store in-process with no
        // daemon discovery and no active model turn; ServiceHost uses
        // the same `?before&limit` endpoint through the client.
        let active_session = {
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
        let host = super::super::SessionExecutionHost::select_if_ready()
            .ok_or_else(|| "inline host state is not built yet".to_string())?;
        let page = host
            .fetch_history(&active_session, before_seq, limit)
            .await
            .map_err(|error| format!("scrollback page failed: {error}"))?;
        let events = page
            .as_array()
            .cloned()
            .or_else(|| {
                page.get("events")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
            })
            .ok_or_else(|| "scrollback page was not an event list".to_string())?;
        Ok(history_page_entries(&events))
    }

    /// The real catalog: the shared route projection — canonical
    /// provider model metadata for API-key configured routes,
    /// broker-reported account model ids for OAuth routes, and the
    /// committed/configured pins as always-present authority rows. Rows
    /// whose availability is unproven carry an explicit
    /// typed-unavailable description instead of fabricating account
    /// state. An empty result is the typed-unavailable state
    /// `open_route_picker` notices.
    async fn model_catalog(&self) -> Vec<rightkit_terminal_ui::nav::ModelChoice> {
        use rightkit_terminal_ui::nav::ModelChoice;
        let committed = crate::tui_host::TurnHost::committed_route(self);
        let committed_provider = self.committed_provider_id();
        let committed_pair = committed
            .model
            .as_deref()
            .map(|model| (model, committed_provider.as_str()));
        let catalog = self.current_route_catalog().await;
        catalog
            .iter()
            .map(|route| {
                // The row id is the OPAQUE selection key when another
                // provider serves the same model — `display_name` stays
                // the native model id for presentation. `current` marks
                // the exact committed (model, provider) row, never just
                // the first same-named model.
                let mut choice = ModelChoice::new(
                    route_selection_id(&catalog, route, committed_pair),
                    route.display_name.clone(),
                )
                .provider(route.provider.clone())
                .current(
                    committed_pair
                        .map(|(model, provider)| model == route.model && provider == route.provider)
                        .unwrap_or(false),
                )
                .default_flag(route.is_default);
                if route.selectable {
                    choice = choice.efforts(effort_choices(
                        route.capability,
                        committed.effort.as_deref(),
                    ));
                } else if let Some(note) = &route.availability_note {
                    choice = choice.description(note.clone());
                }
                choice
            })
            .collect()
    }

    /// The same shared route catalog [`Self::model_catalog`] projects,
    /// grouped by provider for the provider-first `/model` flow and the
    /// `/providers` visibility manager. Grouping itself is pure —
    /// [`group_catalog_by_provider`] — so picker composition is
    /// unit-testable without a session host.
    async fn provider_catalog(&self) -> Vec<rightkit_terminal_ui::nav::ProviderChoice> {
        let committed = crate::tui_host::TurnHost::committed_route(self);
        let committed_provider = self.committed_provider_id();
        let committed_pair = committed
            .model
            .as_deref()
            .map(|model| (model, committed_provider.as_str()));
        let configured_model = {
            let config = super::super::load_current_merged_config();
            let m = config.model.default_model.trim().to_string();
            (!m.is_empty()).then_some(m)
        };
        let (catalog, statuses) = route_catalog_with_statuses(
            committed_pair,
            configured_model
                .as_deref()
                .map(|m| (m, self.provider.as_str())),
        )
        .await;
        let visibility = super::super::load_model_visibility();
        let mut providers = group_catalog_by_provider(
            &catalog,
            &statuses,
            &visibility,
            committed_pair,
            committed.effort.as_deref(),
        );
        // Custom `provider-routes.*` groups carry their configured
        // display name instead of the bare route id.
        {
            let config = super::super::load_current_merged_config();
            for provider in providers
                .iter_mut()
                .filter(|p| super::super::provider_setup::screen_provider(&p.id).is_none())
            {
                if let Some(route) = config.provider_routes.get(&provider.id) {
                    let name = route.display_name.trim();
                    if !name.is_empty() {
                        provider.label = name.to_string();
                    }
                }
            }
        }
        // Vendor CLIs (Claude Code, Antigravity) carry detection facts
        // and their own live model lists; detection spawns the CLI, so
        // keep it off the async executor.
        for provider in providers
            .iter_mut()
            .filter(|p| p.kind == rightkit_terminal_ui::nav::ProviderKind::VendorCli)
        {
            let id = provider.id.clone();
            let hidden = visibility.get(&id).cloned().unwrap_or_default();
            let gathered = tokio::task::spawn_blocking({
                let id = id.clone();
                move || {
                    let facts = super::super::provider_setup::vendor_facts(&id);
                    let models = if facts.installed {
                        super::super::provider_setup::vendor_models(&id)
                    } else {
                        Vec::new()
                    };
                    let hints = super::super::provider_setup::vendor_hints(&id).unwrap_or_default();
                    (facts, models, hints)
                }
            })
            .await;
            if let Ok((facts, models, hints)) = gathered {
                super::super::provider_setup::apply_vendor_facts(
                    provider,
                    &facts,
                    &hints,
                    &models,
                    &hidden,
                    committed_pair,
                );
            }
        }
        providers
    }

    /// `/providers` level-2 actions run in-process through the same
    /// functions `{app} provider ...` calls. The typed key (add /
    /// replace) goes straight to the keychain writer.
    async fn provider_action(
        &self,
        provider: &str,
        action: rightkit_terminal_ui::nav::ProviderAction,
        secret: Option<rightkit_terminal_ui::nav::SecretText>,
    ) -> Result<String, String> {
        super::super::provider_setup::perform_action(
            provider,
            action,
            secret
                .as_ref()
                .map(rightkit_terminal_ui::nav::SecretText::expose),
        )
        .await
    }

    /// `/providers` persistence: the durable `model-visibility.json`
    /// file this host owns. `model` is the real catalog id
    /// (`ProviderModel::model_id`), never the opaque selection key.
    async fn set_model_visibility(
        &self,
        provider: &str,
        model: &str,
        hidden: bool,
    ) -> Result<(), String> {
        super::super::set_model_hidden(provider, model, hidden)
    }

    fn committed_route(&self) -> crate::tui_host::CommittedRoute {
        let mut committed = self
            .committed_route_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if committed.model.is_none() {
            let model = self.turn_model.lock().unwrap_or_else(|e| e.into_inner());
            let id = model.model_id();
            if !id.is_empty() {
                committed.model = Some(id.to_string());
            }
        }
        // A selection parked until the session commits is still the
        // model the next turn runs on — show it rather than "no model".
        if let Some((model, _provider, effort)) = self
            .pending_route
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if !model.is_empty() {
                committed.model = Some(model.clone());
            }
            if effort.is_some() {
                committed.effort = effort.clone();
            }
        }
        committed
    }

    fn pending_route_label(&self) -> Option<String> {
        self.pending_route
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|(model, _provider, effort)| match effort {
                Some(effort) if !model.is_empty() => format!("{model} · {effort}"),
                Some(effort) => format!("effort {effort}"),
                None => model.clone(),
            })
    }

    async fn select_model(&self, model_id: &str) -> Result<(), String> {
        let catalog = self.current_route_catalog().await;
        // The incoming id may be an opaque `provider::model` picker key;
        // decode it against the shared catalog so the EXACT route —
        // provider AND real model id — is what the authority applies.
        let committed_provider = self.committed_provider_id();
        let committed_model = self.committed_route().model;
        let committed = committed_model
            .as_deref()
            .map(|model| (model, committed_provider.as_str()));
        let route = resolve_picker_route(&catalog, model_id, committed)?;
        if !route.selectable {
            return Err(format!(
                "model '{}' is unavailable: {}",
                route.model,
                route
                    .availability_note
                    .as_deref()
                    .unwrap_or("provider has no configured credential")
            ));
        }
        let model = route.model.clone();
        let provider_id = route.provider.clone();
        let capability = route.capability;
        // One atomic update carries BOTH model and effort — never a
        // model commit then a separate effort commit. The committed
        // effort rides along only if the target model accepts it (or
        // its capability is unknown — the committed value is the one
        // level permitted there); anything else is a typed error, not
        // a silent effort change.
        let committed_effort = self
            .committed_route_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .effort
            .clone();
        let effort = match committed_effort {
            Some(effort) => Some(validate_effort_for_route(
                &model,
                capability,
                Some(effort.as_str()),
                effort.as_str(),
            )?),
            None => None,
        };
        self.apply_route_selection(&model, Some(provider_id.as_str()), effort.as_deref())
            .await
    }

    async fn select_effort(&self, effort_id: &str) -> Result<(), String> {
        match self.committed_route().model {
            Some(model) => {
                let catalog = self.current_route_catalog().await;
                // Effort validates against the COMMITTED provider's exact
                // row — the first same-named model in the catalog may be
                // a different provider's capability set.
                let committed_provider = self
                    .committed_provider
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let route = match committed_provider.as_deref() {
                    Some(provider) => catalog
                        .iter()
                        .find(|route| route.model == model && route.provider == provider)
                        .or_else(|| catalog_route_for_model(&catalog, &model)),
                    None => catalog_route_for_model(&catalog, &model),
                };
                let capability = route.and_then(|r| r.capability);
                let committed_effort = self
                    .committed_route_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .effort
                    .clone();
                // Effort is validated against the committed model's real
                // capability BEFORE the route commit — `/effort low` on
                // a reasoning-3 model validates, an unsupported level on
                // a known model fails, and unknown capability permits
                // only the committed value.
                let effort = validate_effort_for_route(
                    &model,
                    capability,
                    committed_effort.as_deref(),
                    effort_id,
                )?;
                // Effort-only commit rides the EXACT committed
                // provider pair — a catalog lookup is only a fallback
                // when no committed provider was recorded, never an
                // inferred different provider.
                let provider_id =
                    committed_provider.or_else(|| Self::provider_for_model(&catalog, &model));
                self.apply_route_selection(&model, provider_id.as_deref(), Some(effort.as_str()))
                    .await
            }
            // No-repo mode keeps effort usable: an effort-only pending
            // selection commits with the first turn's session-create
            // body. An existing pending model/provider tuple is
            // PRESERVED — this never overwrites it with empties — and
            // when a pending model exists the effort is validated
            // against THAT model's capability before it is stored.
            None => {
                let effort = crate::api::normalize_effort(Some(effort_id.to_string()))?
                    .ok_or_else(|| "empty effort selection".to_string())?;
                let has_repo = self
                    .selected_repository
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some();
                if has_repo {
                    return Err("no committed model to set effort on".to_string());
                }
                let pending = self
                    .pending_route
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let effort = if let Some((model, provider, _)) =
                    pending.as_ref().filter(|(model, ..)| !model.is_empty())
                {
                    let catalog = self.current_route_catalog().await;
                    // A pending provider pin resolves THAT row's
                    // capability; bare-model first-match is only the
                    // no-provider fallback.
                    let capability = if provider.is_empty() {
                        catalog_route_for_model(&catalog, model)
                    } else {
                        catalog
                            .iter()
                            .find(|route| route.model == *model && route.provider == *provider)
                    }
                    .and_then(|r| r.capability);
                    validate_effort_for_route(
                        model,
                        capability,
                        pending.as_ref().and_then(|(.., effort)| effort.as_deref()),
                        &effort,
                    )?
                } else {
                    effort
                };
                *self.pending_route.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(merge_pending_route(pending, None, None, Some(effort)));
                Ok(())
            }
        }
    }

    /// The picker's single semantic selector: one validated model+effort
    /// pair through ONE route-authority commit. `effort_id` arrives from
    /// the picker's per-model effort rows (catalog ids only); when absent
    /// the committed effort rides along so a model switch never silently
    /// clears effort.
    async fn select_route(&self, model_id: &str, effort_id: Option<&str>) -> Result<(), String> {
        let catalog = self.current_route_catalog().await;
        // The picker's `SelectModel` id may be an opaque
        // `provider::model` key; decode it here so one atomic commit
        // applies the exact (provider, model) route — never the first
        // same-named model.
        let committed_provider = self.committed_provider_id();
        let committed_model = self.committed_route().model;
        let committed = committed_model
            .as_deref()
            .map(|model| (model, committed_provider.as_str()));
        let route = resolve_picker_route(&catalog, model_id, committed)?;
        if !route.selectable {
            return Err(format!(
                "model '{}' is unavailable: {}",
                route.model,
                route
                    .availability_note
                    .as_deref()
                    .unwrap_or("provider has no configured credential")
            ));
        }
        let model = route.model.clone();
        let provider_id = route.provider.clone();
        let capability = route.capability;
        let committed_effort = self
            .committed_route_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .effort
            .clone();
        // Per-model effort validation happens BEFORE the commit: an
        // explicit picker/cli level is checked against the model's
        // canonical capability; an omitted level carries the committed
        // effort only when that model permits it.
        let effort = match effort_id {
            Some(id) => Some(validate_effort_for_route(
                &model,
                capability,
                committed_effort.as_deref(),
                id,
            )?),
            None => match committed_effort {
                Some(effort) => Some(validate_effort_for_route(
                    &model,
                    capability,
                    Some(effort.as_str()),
                    effort.as_str(),
                )?),
                None => None,
            },
        };
        self.apply_route_selection(&model, Some(provider_id.as_str()), effort.as_deref())
            .await
    }

    /// `(root, label)` rows for the repository list picker: the
    /// host-known enrolled roots (sessions this process bound plus the
    /// current selection), labelled by the directory name.
    fn repository_catalog(&self) -> Vec<(String, String)> {
        let current = self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|scope| scope.root.clone());
        let mut roots = known_repository_roots(
            &self.session_roots.lock().unwrap_or_else(|e| e.into_inner()),
            current.as_deref(),
        );
        match rightkit_memory_client::backend::repository_scope::enrolled_repository_scopes() {
            Ok(scopes) => roots.extend(scopes.into_iter().map(|scope| scope.root)),
            Err(error) => tracing::warn!("repository catalog: {error}"),
        }
        roots.sort();
        roots.dedup();
        roots
            .into_iter()
            .map(|root| {
                let label = std::path::Path::new(&root)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| root.clone());
                (root, label)
            })
            .collect()
    }

    /// The picker's selection goes through the exact same semantic as
    /// `/repo <path>` — busy gate, canonical resolve, durable root
    /// session, then retarget. Errors propagate to the picker's notice.
    async fn select_repository(&self, root: &str) -> Result<(), String> {
        let busy = self
            .turn_cancellation
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|control| control.require_settled().is_err())
            .unwrap_or(false);
        if busy {
            return Err(
                "Cannot switch repository while a turn or approval is in progress.".to_string(),
            );
        }
        match self.select_repository_root(root).await {
            Ok(_) => Ok(()),
            // D18: context unavailable (nothing enrolls) — a real project
            // folder still opens as an unscoped session whose root rides
            // `session_roots`; only a non-folder is refused.
            Err(reason) => {
                let path = std::path::PathBuf::from(root.trim());
                if !is_workspace_candidate(&path) || resolve_repository_selection(root).is_ok() {
                    return Err(reason);
                }
                let canonical = path.canonicalize().unwrap_or(path);
                let canonical = canonical
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .to_string();
                self.start_session_at_root(canonical, None)
                    .await
                    .map(|_| ())
            }
        }
    }

    fn active_directory(&self) -> Option<String> {
        // The directory turns actually run in: the selected scope, else
        // (direct context) the launch directory.
        self.active_workspace_root()
    }

    /// `@` file completion for the composer. The search scope is the
    /// SELECTED canonical repository root (the same scope turns admit
    /// against — after a `/repo` switch the picker must never list the
    /// old tree); the listing itself comes from the canonical read-only
    /// discovery `list_files` runs
    /// (`rightkit_agent_coding_tools::list_files::discover_workspace_files`):
    /// gitignore-aware, noise-filtered, workspace-relative. No
    /// TUI-local scanner, no FileService, no separate ranking
    /// subsystem — the filter below is a bounded substring match and
    /// the popup renders its own fuzzy highlights. The walk runs off
    /// the async executor (`spawn_blocking`) and is capped, so a large
    /// tree is bounded; the drive loop polls discovery alongside input.
    async fn file_search(&self, query: &str) -> Vec<rightkit_terminal_ui::composer::FileMatch> {
        /// Walk cap: plenty for a completion source without letting a
        /// huge tree dominate a keystroke.
        const MAX_SCANNED: usize = 10_000;
        /// Popup row cap on the host side (the popup itself shows at
        /// most `MAX_POPUP_ROWS`; the extra headroom keeps ordering
        /// stable while the popup truncates).
        const MAX_RESULTS: usize = 64;

        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        // The selected repository, else (D18: context unavailable, visibly
        // degraded) the folder turns actually run in — `@` attachment is a
        // file-system convenience and must not need a Membrane binding.
        let Some(root) = self.active_workspace_root().map(std::path::PathBuf::from) else {
            return Vec::new();
        };
        let needle = needle.to_string();
        let walk_root = root.clone();
        let discovered = tokio::task::spawn_blocking(move || {
            rightkit_agent_coding_tools::list_files::discover_workspace_files_bounded(
                &walk_root,
                &walk_root,
                None,
                MAX_SCANNED,
                Some(std::time::Duration::from_millis(250)),
            )
        })
        .await;
        let Ok(Ok((paths, _))) = discovered else {
            return Vec::new();
        };

        // Bounded substring filter + rank (match position, then shorter
        // path — shallower/closer names win ties) with per-char indices
        // for the popup's highlight. `needle` is matched against the
        // lowercase-folded path; indices are char positions of the
        // match span in the folded string.
        let needle_chars: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
        let mut ranked: Vec<(usize, usize, String, Vec<u32>)> = paths
            .into_iter()
            .filter_map(|path| {
                // Attachment spelling is portable Markdown, not a native
                // path display; normalize before matching and highlighting.
                let path = path.replace('\\', "/");
                let hay: Vec<char> = path.chars().flat_map(|c| c.to_lowercase()).collect();
                let start = hay
                    .windows(needle_chars.len())
                    .position(|window| window == needle_chars.as_slice())?;
                let indices = (start..start + needle_chars.len())
                    .map(|i| i as u32)
                    .collect();
                Some((start, path.len(), path, indices))
            })
            .collect();
        ranked.sort();
        ranked
            .into_iter()
            .take(MAX_RESULTS)
            .map(
                |(start, _len, path, indices)| rightkit_terminal_ui::composer::FileMatch {
                    score: start as u32,
                    path: std::path::PathBuf::from(&path),
                    match_type: rightkit_terminal_ui::composer::MatchType::File,
                    root: root.clone(),
                    indices: Some(indices),
                },
            )
            .collect()
    }

    fn take_startup_picker(&self) -> Option<crate::tui_host::PickerRequest> {
        let mut queue = self
            .startup_pickers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        (!queue.is_empty()).then(|| queue.remove(0))
    }

    fn take_picker_request(&self) -> Option<crate::tui_host::PickerRequest> {
        self.picker_request
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    async fn search_session_content(&self, query: &str) -> Vec<(String, String, String)> {
        // The resume picker's content search: the inline host's own store, in-process.
        if crate::main_runtime::service_host_explicitly_selected() {
            return Vec::new();
        }
        super::super::InlineHost::search_sessions_content(query).await
    }

    async fn project_catalog(&self) -> Vec<crate::tui_projects::ProjectEntry> {
        let rows = if crate::main_runtime::service_host_explicitly_selected() {
            match self.daemon_client().await {
                Ok(client) => client.list_sessions().await.unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        } else {
            super::super::InlineHost::list_all_sessions()
                .await
                .unwrap_or_default()
        };
        let mut projects: std::collections::BTreeMap<String, Vec<crate::tui_projects::ChatEntry>> =
            std::collections::BTreeMap::new();
        for row in rows {
            let Some(id) = row.get("id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let root = row
                .get("workspaceRoot")
                .or_else(|| row.get("workspace"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim();
            if root.is_empty() {
                continue;
            }
            let title = session_picker_label(&row)
                .await
                .unwrap_or_else(|| id.to_string());
            let updated = row
                .get("updatedAt")
                .or_else(|| row.get("updated_at"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            projects
                .entry(root.to_string())
                .or_default()
                .push(crate::tui_projects::ChatEntry {
                    id: id.to_string(),
                    title,
                    updated,
                });
        }
        projects
            .into_iter()
            .map(|(root, mut chats)| {
                chats.sort_by(|a, b| b.updated.cmp(&a.updated));
                crate::tui_projects::ProjectEntry {
                    label: crate::tui_projects::project_label(&root),
                    root,
                    chats,
                }
            })
            .collect()
    }

    fn current_session(&self) -> Option<String> {
        let id = self.rewind_session_id();
        (!id.is_empty()).then_some(id)
    }

    fn tui_settings(&self) -> crate::tui_projects::TuiSettings {
        crate::tui_projects::TuiSettings::from_config(
            &super::super::load_current_merged_config().tui,
        )
    }

    async fn model_rows(&self) -> Vec<(String, String, bool)> {
        let config = super::super::load_current_merged_config();
        let mut rows = Vec::new();
        for provider in super::super::provider_rows().await {
            if !provider.signed_in {
                continue;
            }
            let models = super::super::provider_model_ids(&config, &provider.id)
                .await
                .unwrap_or_default();
            for model in models {
                let on =
                    provider.enabled && !super::super::model_is_off(&config, &provider.id, &model);
                rows.push((provider.id.clone(), model, on));
            }
        }
        rows
    }

    async fn keep_default_model(&self, provider: &str, model: &str) -> Result<String, String> {
        let (value, path) =
            super::super::set_config("model.default-model", &format!("{provider}/{model}"))?;
        let used =
            crate::tui_host::TurnHost::select_model(self, &format!("{provider}::{model}")).await;
        let kept = format!(
            "Default model: {} (saved in {})",
            value.as_str().unwrap_or(model),
            path.display()
        );
        match used {
            Ok(()) => Ok(kept),
            Err(reason) => Ok(format!("{kept}. Not used in this chat: {reason}")),
        }
    }

    async fn settings_rows(&self) -> Vec<(String, crate::tui_projects::PickAction)> {
        use crate::tui_projects::{setting_row, PickAction};
        let config = super::super::load_current_merged_config();
        let workspace = crate::tui_host::TurnHost::active_directory(self);
        let from = |key: &str| super::super::setting_source(key, workspace.as_deref());
        let mut rows = Vec::new();

        // Only what is set up, turned off or the user's own: the rest is one row.
        let providers = super::super::provider_rows().await;
        let mine = |p: &&super::super::ProviderRow| p.signed_in || !p.enabled || p.kind == "route";
        for p in providers.iter().filter(mine) {
            let mut value = p.status.clone();
            if !p.enabled {
                value = format!("off · {value}");
            }
            let origin = p.credential.clone().unwrap_or_default();
            rows.push((
                setting_row("Providers", &p.id, &value, &origin),
                PickAction::OpenProviders,
            ));
        }
        rows.push((
            setting_row(
                "Providers",
                "add or sign in",
                &format!(
                    "{} not set up",
                    providers.iter().filter(|p| !mine(p)).count()
                ),
                "",
            ),
            PickAction::OpenProviders,
        ));
        rows.push((
            setting_row("Providers", "add your own server", "", ""),
            PickAction::AddServer,
        ));

        let models = crate::tui_host::TurnHost::model_rows(self).await;
        let on = models.iter().filter(|row| row.2).count();
        rows.push((
            setting_row(
                "Models",
                "on and off",
                &format!("{on} on · {} off", models.len() - on),
                "",
            ),
            PickAction::OpenModels,
        ));

        for (name, key, value) in [
            ("model", "model.default-model", &config.model.default_model),
            (
                "helper model",
                "model.small-model",
                &config.model.small_model,
            ),
            ("plan model", "model.plan-model", &config.model.plan_model),
        ] {
            let shown = if value.is_empty() { "not set" } else { value };
            rows.push((
                setting_row("Defaults", name, shown, from(key)),
                PickAction::ChooseModel(key.to_string()),
            ));
        }
        let efforts = ["low", "medium", "high", "xhigh", "max"];
        let effort = config.session.effort.as_str();
        let next = efforts
            .iter()
            .position(|have| *have == effort)
            .and_then(|at| efforts.get(at + 1))
            .copied()
            .unwrap_or(if effort == "max" { "" } else { "low" });
        rows.push((
            setting_row(
                "Defaults",
                "effort",
                if effort.is_empty() {
                    "the model's own"
                } else {
                    effort
                },
                from("session.effort"),
            ),
            PickAction::SetSetting(
                "session.effort".to_string(),
                (!next.is_empty()).then(|| next.to_string()),
            ),
        ));

        let mode = match config.permissions.mode.as_str() {
            "" => "ask",
            set => set,
        };
        for (name, value, means) in [
            ("ask first", "ask", "ask before edits and commands"),
            (
                "edit freely",
                "accept-edits",
                "edit files; ask before commands",
            ),
            (
                "work alone",
                "auto-safe",
                "run safe actions; refuse destructive ones",
            ),
            (
                "plan only",
                "plan",
                "change nothing until a plan is approved",
            ),
        ] {
            let chosen = value == mode;
            rows.push((
                setting_row(
                    "Permissions",
                    &format!("{} {name}", if chosen { "●" } else { "○" }),
                    means,
                    if chosen { from("permissions.mode") } else { "" },
                ),
                PickAction::SetSetting("permissions.mode".to_string(), Some(value.to_string())),
            ));
        }

        let levels = ["off", "error", "warn", "info", "debug", "trace"];
        let level = match config.log.level.as_str() {
            "" => "off",
            set => set,
        };
        let at = levels.iter().position(|have| *have == level).unwrap_or(0);
        rows.push((
            setting_row("Logging", "level", level, from("log.level")),
            PickAction::SetSetting(
                "log.level".to_string(),
                Some(levels[(at + 1) % levels.len()].to_string()),
            ),
        ));
        let folder = crate::cli_log::log_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        rows.push((
            setting_row("Logging", "folder", &folder, ""),
            PickAction::Show(folder),
        ));
        rows.push((
            setting_row("Logging", "last lines", "show them in the chat", ""),
            PickAction::ShowLog,
        ));
        rows.push((
            setting_row("Usage", "this chat", "/usage and /cost", ""),
            PickAction::Show(
                "Type /usage or /cost in the chat. Totals over days are not built.".to_string(),
            ),
        ));
        let file = super::super::user_config_file()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        rows.push((
            setting_row("File", "config.toml", &file, ""),
            PickAction::Show(file),
        ));
        rows
    }

    async fn apply_setting(&self, key: &str, value: Option<&str>) -> Result<String, String> {
        let path = match value {
            Some(value) => {
                let value = match key {
                    // The list hands over the model's own name.
                    "model.small-model" | "model.plan-model" => {
                        let (table, name) = super::super::split_key(key)?;
                        super::super::write_user_config_key(
                            table,
                            name,
                            Some(&toml::Value::String(value.to_string())),
                        )?
                    }
                    _ => super::super::set_config(key, value)?.1,
                };
                value
            }
            None => {
                let (table, name) = super::super::split_key(key)?;
                super::super::write_user_config_key(table, name, None)?
            }
        };
        let workspace = crate::tui_host::TurnHost::active_directory(self);
        // A folder's own config.toml wins over the saved value, so the live chat is left unchanged.
        let folder_wins = super::super::setting_source(key, workspace.as_deref()) == "workspace";
        let mut live_refusal = None;
        match (key, value) {
            ("permissions.mode", Some(mode)) if !folder_wins => {
                if let Some(mode) = preset_permission_mode(mode) {
                    self.store_permission_mode(mode);
                }
            }
            ("session.effort", Some(effort)) if !folder_wins => {
                // The setting is saved either way; a refused level is reported, not dropped.
                if let Err(reason) = crate::tui_host::TurnHost::select_effort(self, effort).await {
                    live_refusal = Some(reason);
                }
            }
            _ => {}
        }
        let message = if folder_wins {
            format!("Saved, but this folder's own config.toml sets `{key}` and wins here.")
        } else {
            match value {
                Some(value) => format!("{key} = {value}, saved in {}", path.display()),
                None => format!("{key} removed from {}", path.display()),
            }
        };
        Ok(match live_refusal {
            Some(reason) => {
                format!("{message}. The live chat did not change its effort: {reason}")
            }
            None => message,
        })
    }

    async fn switch_model(&self, provider: &str, model: &str, off: bool) -> Result<(), String> {
        super::super::set_model_hidden(provider, model, off)
    }

    fn log_tail(&self) -> String {
        super::super::log_tail(12)
    }

    fn check_server_name(&self, name: &str) -> Result<(), String> {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("A name is letters, digits, - and _".to_string());
        }
        if super::super::load_current_merged_config()
            .provider_routes
            .contains_key(name)
            || super::super::provider_setup::screen_provider(name).is_some()
        {
            return Err(format!("`{name}` is taken: choose another name"));
        }
        Ok(())
    }

    async fn server_models(
        &self,
        draft: &crate::tui_projects::ServerDraft,
    ) -> Result<Vec<String>, String> {
        super::super::provider_setup::list_server_models(
            &draft.address,
            &draft.protocol,
            draft.key.as_ref().map(|key| key.expose()),
        )
        .await
    }

    async fn add_server(&self, draft: &crate::tui_projects::ServerDraft) -> Result<String, String> {
        self.check_server_name(&draft.name)?;
        let ticked: Vec<&str> = draft
            .models
            .iter()
            .filter(|model| model.1)
            .map(|model| model.0.as_str())
            .collect();
        let first = *ticked.first().ok_or("no model is ticked")?;
        // A host with no keychain keeps a route's key in `.env` under a name the route points to.
        let store = rightkit_llm::agent_providers::host_credentials::host().has_store();
        let key_env = (draft.key.is_some() && !store).then(|| {
            format!(
                "{}_{}_API_KEY",
                rightkit_agent_config::env_prefix(),
                draft.name.to_ascii_uppercase().replace('-', "_")
            )
        });
        super::super::add_provider(
            &draft.name,
            &draft.address,
            first,
            Some(&draft.protocol),
            key_env.as_deref(),
        )?;
        let table = format!("provider-routes.{}", draft.name);
        if let Some(key) = &draft.key {
            match &key_env {
                Some(name) => rightkit_llm::agent_providers::host_credentials::host()
                    .save_dotenv_value(name, key.expose())?,
                None => {
                    // The route says it needs a key before the store takes one.
                    super::super::write_user_config_key(
                        &table,
                        "api-key-required",
                        Some(&toml::Value::Boolean(true)),
                    )?;
                    super::super::provider_setup::store_key(&draft.name, key.expose())?;
                }
            }
        }
        if ticked.len() > 1 {
            let more = ticked[1..]
                .iter()
                .map(|model| toml::Value::String(model.to_string()))
                .collect();
            super::super::write_user_config_key(&table, "models", Some(&toml::Value::Array(more)))?;
        }
        let kept = self.keep_default_model(&draft.name, first).await?;
        Ok(format!("Server `{}` added. {kept}", draft.name))
    }

    async fn set_tui_setting(&self, key: &str, value: &str) -> Result<String, String> {
        let config_path = crate::tui_projects::user_config_path()
            .ok_or_else(|| "cannot determine user config path".to_string())?;
        crate::tui_projects::config_value(key, value)?;
        // Validate against a scratch config first, so an invalid key or value never reaches the
        // locked read-modify-write below.
        crate::tui_projects::apply_tui_setting(
            &mut rightkit_agent_config::HostConfig::default(),
            key,
            value,
        )?;
        let loader = rightkit_agent_config::ConfigLoader::new();
        // The user file alone, edited under the config lock shared with every other writer.
        loader
            .update_user_from(
                |loader| match std::fs::read_to_string(&config_path) {
                    Ok(contents) => loader.load_str(&contents),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Ok(rightkit_agent_config::HostConfig::default())
                    }
                    Err(error) => Err(rightkit_agent_config::ConfigError::Io(error.to_string())),
                },
                |config| {
                    let _ = crate::tui_projects::apply_tui_setting(config, key, value);
                },
            )
            .map_err(|e| format!("save TUI setting: {e}"))?;
        Ok(format!("{key} updated"))
    }

    async fn goal_op(&self, op: &str, text: Option<&str>) -> Result<serde_json::Value, String> {
        let session_id = self.rewind_session_id();
        // Startup/maintenance only project existing goal state. Joining a
        // cold context build here blocks the terminal before its first frame.
        let host = if op == "get" && !super::super::service_host_explicitly_selected() {
            super::super::SessionExecutionHost::select_if_ready()
                .ok_or_else(|| "Goal state is not ready yet".to_string())?
        } else {
            super::super::SessionExecutionHost::select().await?
        };
        if op != "get" {
            // A fresh TUI session has no durable/live row until its first turn is admitted;
            // goals are session state, so materialize the canonical root session first
            // (idempotent) instead of letting the goal route answer 404.
            // The selection guard must be released before `active_directory`
            // re-locks the same mutex (a held temporary guard deadlocked
            // `/goal set` and froze the whole TUI frame loop).
            let selected_root = self
                .selected_repository
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|scope| scope.root.clone());
            let workspace_root = selected_root
                .or_else(|| crate::tui_host::TurnHost::active_directory(self))
                .ok_or_else(|| {
                    "goal needs a project: open one (Ctrl+B) or launch inside a folder".to_string()
                })?;
            let (provider, model, effort) = self.next_repository_route();
            ensure_root_session(
                &session_id,
                &workspace_root,
                &provider,
                model.as_deref(),
                effort,
            )
            .await?;
        }
        let mut body = host.goal_op(&session_id, op, text).await?;
        if op != "get" {
            // Mutation routes answer with an acknowledgement (`{"set":true,...}`),
            // not the goal snapshot the footer chip and status text project.
            if let Ok(snapshot) = host.goal_op(&session_id, "get", None).await {
                body = snapshot;
            }
        }
        *self.goal_chip.lock().unwrap_or_else(|e| e.into_inner()) =
            crate::tui_projects::goal_chip(&body);
        if op == "set" {
            *self
                .followup_prompt
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = text.map(str::to_string);
        }
        Ok(body)
    }

    async fn session_action(
        &self,
        action: &str,
        session_id: &str,
        value: Option<&str>,
    ) -> Result<String, String> {
        let host = super::super::SessionExecutionHost::select().await?;
        let here = (action == "fork_here")
            .then(|| self.active_directory())
            .flatten();
        let (action, value) = match (action, here.as_deref()) {
            ("fork_here", Some(folder)) => ("fork_into", Some(folder)),
            ("fork_here", None) => ("fork", value),
            other => (other.0, value),
        };
        let response = host.session_action(action, session_id, value).await?;
        if action == "export" {
            return response
                .get("content")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "session export returned no content".to_string());
        }
        Ok(match action {
            "fork" | "fork_back" | "fork_into" => format!(
                "Forked session {}",
                response
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
            ),
            "archive" => format!("Archived session {session_id}"),
            "delete" => format!("Deleted session {session_id}"),
            "rename" => format!("Renamed session {session_id}"),
            _ => response.to_string(),
        })
    }

    async fn insights(&self) -> Result<String, String> {
        let host = super::super::SessionExecutionHost::select().await?;
        let root = self.active_directory();
        let result = host.insights(root.as_deref()).await?;
        serde_json::to_string_pretty(&result)
            .map_err(|error| format!("format Insights report: {error}"))
    }

    async fn session_tree_rows(&self) -> Result<Vec<serde_json::Value>, String> {
        if crate::main_runtime::service_host_explicitly_selected() {
            return self.daemon_client().await?.list_sessions().await;
        }
        match self.active_workspace_root() {
            Some(root) => super::super::InlineHost::list_sessions_for_workspace(&root).await,
            None => Ok(Vec::new()),
        }
    }

    async fn session_log(&self, session_id: &str) -> Result<String, String> {
        let host = super::super::SessionExecutionHost::select().await?;
        let events = host.events_after(session_id, 0).await?;
        let mut lines = Vec::with_capacity(events.len().min(500));
        for event in events.iter().rev().take(500).rev() {
            let seq = event
                .get("seq")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or_default();
            let kind = event
                .get("$kind")
                .or_else(|| event.get("kind"))
                .or_else(|| event.get("type"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let timestamp = event
                .get("createdAt")
                .or_else(|| event.get("created_at"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-");
            lines.push(format!("{seq:>8}  {timestamp}  {kind}"));
        }
        if events.len() > 500 {
            lines.insert(
                0,
                format!("Showing latest 500 of {} durable events", events.len()),
            );
        }
        let body = if lines.is_empty() {
            "No durable events recorded yet.".to_string()
        } else {
            lines.join("\n")
        };
        Ok(format!("Session event trace · {session_id}\n{body}"))
    }

    async fn hooks_status(&self) -> Result<String, String> {
        let host = super::super::SessionExecutionHost::select().await?;
        let status = host.hooks_status().await?;
        // Compact and redacted: a summary line plus one line per CONFIGURED hook (values
        // are never part of the status). The full per-event matrix stays at `/hooks/status`.
        let count = |key: &str| {
            status
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        let entries = status
            .get("hooks")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut text = format!(
            "{} configured (command {}, url {}, mcp {}); {} hook slots available",
            count("totalConfigured"),
            count("commandConfigured"),
            count("urlConfigured"),
            count("mcpConfigured"),
            entries.len(),
        );
        for entry in entries.iter().filter(|entry| {
            entry.get("configured").and_then(serde_json::Value::as_bool) == Some(true)
        }) {
            text.push_str(&format!(
                "
  {} ({}): configured via {}",
                entry
                    .get("event")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("?"),
                entry
                    .get("kind")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("?"),
                entry
                    .get("envVar")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("?"),
            ));
        }
        Ok(text)
    }

    fn keeps_warm(&self) -> bool {
        self.keeps_warm.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn goal_chip(&self) -> Option<String> {
        self.goal_chip
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn stage_inline_shell(&self, text: &str) -> bool {
        if rightkit_agent_skills::inline_shell::find_markers(text).is_empty() {
            return false;
        }
        *STAGED_INLINE_PROMPT
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(text.to_string());
        true
    }

    fn inline_shell_staged(&self, text: &str) -> bool {
        STAGED_INLINE_PROMPT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            == Some(text)
    }

    fn take_followup_prompt(&self) -> Option<String> {
        self.followup_prompt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn context_degraded_reason(&self) -> Option<String> {
        if crate::main_runtime::service_host_explicitly_selected() {
            return self
                .service_context_reason
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
        }
        super::super::SessionExecutionHost::select_if_ready()
            .and_then(|host| host.context_degraded_reason())
    }

    fn context_host(&self) -> Option<String> {
        if !crate::host_options::membrane_resident_host() {
            return None;
        }
        if crate::main_runtime::service_host_explicitly_selected() {
            return self
                .service_context_host
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
        }
        super::super::SessionExecutionHost::select_if_ready().and_then(|host| host.context_host())
    }

    async fn workspace_trust(
        &self,
        root: &str,
    ) -> Result<rightkit_agent_policy::WorkspaceTrust, String> {
        Ok(crate::main_runtime::workspace_trust_for(root))
    }

    async fn trust_workspace(&self, root: &str) -> Result<(), String> {
        crate::main_runtime::trust_workspace(root)
    }

    async fn workspace_diff(&self, turn_only: bool) -> Result<String, String> {
        use rightkit_agent_coding_tools::Tool;
        let root = self
            .active_directory()
            .ok_or_else(|| "No workspace is selected".to_string())?;
        let trust = crate::main_runtime::workspace_trust_for(&root);
        let workspace = std::path::PathBuf::from(&root);
        let mut args = serde_json::json!({"repo_path": workspace, "staged": false});
        let mut prefix = String::new();
        if turn_only {
            // Scope from the FileService receipts the run-changes store
            // captured since the last turn started. That store lives in the
            // process that ran the turn, so a ServiceHost session cannot
            // answer here; say so rather than show a wrong empty diff.
            if crate::main_runtime::service_host_explicitly_selected() {
                return Err("/diff turn is unavailable for a ServiceHost session".to_string());
            }
            // The view may hold the `"local"` placeholder; run ids carry the
            // engine's real session id.
            let session_id = self.resolve_turn_session(&self.rewind_session_id());
            let since = LAST_TURN_START
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
                .ok_or_else(|| "No turn has run yet".to_string())?;
            let canonical = |path: &str| {
                std::fs::canonicalize(path).unwrap_or_else(|_| std::path::PathBuf::from(path))
            };
            let root_key = canonical(&root);
            let mut paths: Vec<String> = Vec::new();
            // `GitDiffTool` refuses pathspec metacharacters and then fails
            // the whole call, so such paths are listed instead of diffed.
            let mut skipped: Vec<String> = Vec::new();
            for (_, entry) in crate::api_run_changes::shared_run_changes_store()
                .session_entries_since(&session_id, &since)
            {
                if canonical(&entry.workspace_root) != root_key {
                    continue;
                }
                for path in std::iter::once(entry.path).chain(entry.original_path) {
                    let target = if path.contains(['[', ']', '*', '?']) {
                        &mut skipped
                    } else {
                        &mut paths
                    };
                    if !target.contains(&path) {
                        target.push(path);
                    }
                }
            }
            let skipped_note = if skipped.is_empty() {
                String::new()
            } else {
                format!(
                    "Changed but not diffable by path (pathspec characters): {}\n",
                    skipped.join(", ")
                )
            };
            if paths.is_empty() {
                return Err(format!("{skipped_note}No file changes in the last turn"));
            }
            args["paths"] = serde_json::json!(paths);
            prefix = skipped_note;
        }
        let context = rightkit_agent_coding_tools::ToolContext::new(
            self.current_session_id(),
            &workspace,
            rightkit_agent_policy::PermissionMode::Ask,
            trust,
        );
        let result = rightkit_agent_coding_tools::git_diff::GitDiffTool
            .execute(args, &context)
            .await;
        if result.is_error {
            Err(result.content)
        } else {
            Ok(format!("{prefix}{}", result.content))
        }
    }

    async fn worktree_action(&self, action: &str, args: &[&str]) -> Result<String, String> {
        let root = self
            .active_directory()
            .ok_or_else(|| "No workspace is selected".to_string())?;
        let host = super::super::SessionExecutionHost::select().await?;
        let result = host.worktree_action(action, &root, args).await?;
        serde_json::to_string_pretty(&result)
            .map_err(|error| format!("format worktree result: {error}"))
    }

    fn spawn_agent_turn(
        &self,
        agent_id: &rightkit_terminal_ui::nav::AgentId,
        prompt: String,
    ) -> Result<tokio::task::JoinHandle<i32>, String> {
        let child_id = agent_id.0.clone();
        let catalog = tokio::runtime::Handle::try_current()
            .map_err(|error| format!("agent chat needs an active runtime: {error}"))?;
        let control = super::super::RunCancellation::new();
        *self
            .agent_turn
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(control.clone());
        let notices = std::sync::Arc::clone(&self.host_events);
        Ok(catalog.spawn(async move {
            let result = async {
                let host = super::super::SessionExecutionHost::select().await?;
                let snapshot = host
                    .session_snapshot(&child_id)
                    .await?
                    .ok_or_else(|| format!("agent session `{child_id}` no longer exists"))?;
                let workspace = snapshot
                    .get("workspaceRoot")
                    .or_else(|| snapshot.get("workspace"))
                    .and_then(serde_json::Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "agent session has no workspace root".to_string())?
                    .to_string();
                let model = snapshot
                    .get("model")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| "agent session has no model route".to_string())?
                    .to_string();
                let provider = snapshot
                    .get("providerId")
                    .or_else(|| snapshot.get("provider"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let effort = snapshot
                    .get("effort")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let mut args = build_turn_args(
                    prompt,
                    &child_id,
                    &provider,
                    Some(&model),
                    Some(workspace),
                    effort,
                    true,
                );
                args.permission_mode = Some(rightkit_agent_policy::PermissionMode::Ask);
                let seen = host
                    .events_after(&child_id, 0)
                    .await?
                    .iter()
                    .map(daemon_event_seq_of)
                    .max()
                    .unwrap_or(0);
                // This chat has no surface for cards, so what the turn asks is refused at once.
                let code = tokio::select! {
                    code = super::super::run_session_controlled(args, control.clone()) => code,
                    never = refuse_unseen_cards(&host, &child_id, seen, &control, &notices) => {
                        match never {}
                    }
                };
                Ok::<i32, String>(code)
            }
            .await;
            match result {
                Ok(code) => code,
                Err(error) => {
                    tracing::warn!(%error, "live agent chat failed");
                    // No engine turn ran, so there is nothing for Stop to wait for.
                    control.settled();
                    1
                }
            }
        }))
    }

    async fn rewind_points(&self) -> Result<Vec<crate::api_sessions::rewind::RewindPoint>, String> {
        let active_session = self.rewind_session_id();
        let host = super::super::SessionExecutionHost::for_session_ops().await?;
        host.rewind_points(&active_session).await
    }

    async fn rewind_to(
        &self,
        point: &crate::api_sessions::rewind::RewindPoint,
        mode: crate::api_sessions::rewind::RewindMode,
    ) -> Result<crate::api_sessions::rewind::RewindReport, String> {
        let active_session = self.rewind_session_id();
        let host = super::super::SessionExecutionHost::for_session_ops().await?;
        host.rewind_to(&active_session, point, mode).await
    }

    async fn redo_last_undo(&self) -> Result<crate::api_sessions::rewind::RewindReport, String> {
        let active_session = self.rewind_session_id();
        let host = super::super::SessionExecutionHost::for_session_ops().await?;
        host.redo_last_undo(&active_session).await
    }
}

// ── P1-5 live agent transcript: pure event→line/cursor helpers ──────────────
//
// Extracted from the host so the cursor-refresh and bounding properties are
// unit-testable without a daemon or a terminal.

/// How many events a transcript excerpt/poll renders at most: always the
/// NEWEST window, never an unbounded dump.
pub(in super::super) const AGENT_TRANSCRIPT_WINDOW: usize = 40;

/// Per-event text clip length for display lines.
pub(in super::super) const AGENT_EVENT_CLIP_CHARS: usize = 500;

pub(in super::super) fn daemon_event_seq_of(event: &serde_json::Value) -> i64 {
    event
        .get("seq")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0)
}

/// Preserve daemon event families at TUI boundary. Unknown wire events
/// remain explicit system entries rather than masquerading as assistant
/// prose, so future daemon additions cannot silently flatten timeline
/// semantics.
pub(in super::super) fn project_owned_interaction(
    event: rightkit_terminal_ui::transcript::timeline::DaemonEvent,
    can_respond: bool,
) -> rightkit_terminal_ui::transcript::timeline::DaemonEvent {
    use rightkit_terminal_ui::transcript::timeline::DaemonEvent;
    if can_respond {
        return event;
    }
    match event {
        DaemonEvent::UserQuestionAsked { questions, .. } => DaemonEvent::System {
            text: format!(
                "Historical question: {}",
                questions
                    .iter()
                    .map(|question| question.question.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        },
        DaemonEvent::PlanPresented { plan, .. } => DaemonEvent::System {
            text: format!("Historical plan: {plan}"),
        },
        event => event,
    }
}

/// Set once the unpriced-model notice has been shown in the transcript (PROV-13).
pub(in super::super) static UNPRICED_MODEL_NOTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// One-line, user-facing notice for an UNEXPECTED prompt-cache break
/// (expected ones are suppressed; the durable event and `/usage` keep them).
pub(in super::super) fn prompt_cache_break_notice(event: &serde_json::Value) -> String {
    let lost = event
        .get("tokensLost")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let reason = event
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let cost = event
        .get("estimatedCostLost")
        .and_then(serde_json::Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost > 0.0)
        .map(|cost| format!(", ~${cost:.4}"))
        .unwrap_or_default();
    let detail = event
        .get("detail")
        .and_then(serde_json::Value::as_str)
        .filter(|detail| !detail.is_empty())
        .map(|detail| format!(": {detail}"))
        .unwrap_or_default();
    format!("Prompt cache miss ({reason}): {lost} tokens re-billed{cost}{detail}")
}

/// A hook that failed without blocking (`hookError`): one line naming the event and the cause.
pub(in super::super) fn hook_error_notice(event: &serde_json::Value) -> String {
    let hook_event = event
        .get("hookEvent")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("A");
    let error = event
        .get("error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();
    if error.is_empty() {
        format!("{hook_event} hook failed; the turn went on.")
    } else {
        format!("Hook error (the turn went on): {error}")
    }
}
